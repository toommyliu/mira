mod schedule;

use std::{
    cell::Cell, collections::BTreeMap, fs, future, io, path::PathBuf, ptr::NonNull, time::Duration,
};

use anyhow::Context as _;
use block2::RcBlock;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Utc};
use chrono_tz::{America::New_York, Tz};
use gpui::{App, AsyncApp, Global, SharedString, Task};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSSystemClockDidChangeNotification,
    NSSystemTimeZoneDidChangeNotification, NSTimeZone,
};
use serde::{
    Deserialize, Serialize,
    de::{
        IntoDeserializer as _,
        value::{Error, StrDeserializer},
    },
};

#[cfg(test)]
pub(crate) use self::schedule::Move;
pub(crate) use self::schedule::{Dailies, Days, Due, RunResult, ScheduleOutcome, ScheduleTrigger};
use self::schedule::{SavedSchedule, Schedule};
use crate::{
    accounts::{self, AccountsStore, setups::SetupId},
    data_file::{self, FileRevision},
    script_inputs,
};

const UNREAD_WAIT: Duration = Duration::from_secs(60);

struct ScheduleStore {
    path: PathBuf,
    schedules: BTreeMap<SetupId, Schedule>,
    revision: Option<FileRevision>,
    left_out: bool,
    converted: bool,
    unread: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum SaveOutcome {
    Saved,
    ChangedOutside,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScheduleError {
    #[error("Save the setup before scheduling it.")]
    Unsaved,
    #[error("Mira couldn't save the setup, so it didn't save the schedule. Try again.")]
    SetupUnsaved(#[source] io::Error),
    #[error("The setup changed. Save the schedule again.")]
    SetupChanged,
    #[error("{0}")]
    Overlap(String),
    #[error(
        "Mira can't read schedules.json, so it can't change schedules. Check the file's permissions, then try again."
    )]
    Unread,
    #[error("Couldn't back up unreadable schedules: {0}")]
    Backup(io::Error),
    #[error("{0}")]
    Write(#[from] io::Error),
}

impl ScheduleError {
    pub(crate) fn retries(&self) -> bool {
        matches!(self, Self::Backup(_) | Self::Write(_))
    }
}

#[derive(Deserialize)]
struct Saved {
    setups: serde_json::Map<String, serde_json::Value>,
}

#[derive(Serialize)]
struct File<'a> {
    setups: &'a BTreeMap<SetupId, Schedule>,
}

impl ScheduleStore {
    fn unread(path: PathBuf) -> Self {
        Self {
            path,
            schedules: BTreeMap::new(),
            revision: None,
            left_out: false,
            converted: false,
            unread: true,
        }
    }

    fn open(path: PathBuf) -> Self {
        let mut store = Self::unread(path);
        store.unread = false;
        store.revision = FileRevision::of(&store.path).ok().flatten();
        match fs::read(&store.path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(saved) => {
                    let taken: Vec<_> = saved
                        .setups
                        .values()
                        .filter_map(|entry| {
                            ScheduleTrigger::deserialize(entry.get("trigger")?).ok()
                        })
                        .map(|trigger| trigger.at)
                        .collect();
                    for (key, entry) in saved.setups {
                        if let Err(error) = store.load(&key, entry, &taken) {
                            tracing::warn!(%error, key, "left out a schedule that couldn't be read");
                            store.left_out = true;
                        }
                    }
                }
                Err(error) => {
                    if data_file::set_aside(&store.path, &error) {
                        store.revision = None;
                    } else {
                        store.unread = true;
                    }
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if data_file::is_damaged(&error) => {
                if data_file::set_aside(&store.path, &error) {
                    store.revision = None;
                } else {
                    store.unread = true;
                }
            }
            Err(error) => {
                tracing::error!(%error, path = %store.path.display(), "couldn't read the schedules");
                store.unread = true;
            }
        }
        store
    }

    fn load(
        &mut self,
        key: &str,
        entry: serde_json::Value,
        taken: &[NaiveTime],
    ) -> anyhow::Result<()> {
        let setup = SetupId::deserialize(key.into_deserializer() as StrDeserializer<Error>)?;
        anyhow::ensure!(
            serde_json::to_value(setup)? == key,
            "its key isn't a setup's id as Mira writes it"
        );
        anyhow::ensure!(
            entry.get("enabled") != Some(&serde_json::Value::Bool(false)),
            "it was switched off"
        );
        let saved = SavedSchedule::deserialize(entry)?;
        let converted = saved.follows_the_reset();
        let schedule = match system_zone() {
            Some(zone) => saved.at_a_fixed_time(taken, &zone),
            None => saved.at_a_fixed_time(taken, &Local),
        }
        .context("its next run is out of range")?;
        self.schedules.insert(setup, schedule);
        self.converted |= converted;
        Ok(())
    }

    fn save(&mut self) -> Result<SaveOutcome, ScheduleError> {
        if self.unread {
            return Err(ScheduleError::Unread);
        }
        accounts::with_schedule_lock(|| {
            if FileRevision::contents_changed(&self.path, self.revision)? {
                return Ok(SaveOutcome::ChangedOutside);
            }
            if self.left_out {
                let backup = data_file::copy_aside(&self.path).map_err(ScheduleError::Backup)?;
                tracing::warn!(backup = %backup.display(), "kept a copy of the schedules that couldn't be read");
                self.left_out = false;
            }
            let file = File {
                setups: &self.schedules,
            };
            data_file::write_json(&self.path, &file)?;
            self.converted = false;
            self.revision = FileRevision::of(&self.path).ok().flatten();
            Ok(SaveOutcome::Saved)
        })
    }

    fn awaits(&self, due: &Due) -> bool {
        self.schedules
            .get(&due.setup)
            .is_some_and(|schedule| schedule.through == due.at)
    }
}

struct Retry {
    warning: SharedString,
    _task: Task<()>,
}

pub(crate) struct ScheduleDriver {
    store: ScheduleStore,
    now: Box<dyn Fn() -> DateTime<Utc>>,
    wake: async_channel::Sender<()>,
    woken: async_channel::Receiver<()>,
    retry: Option<Retry>,
    dailies: Cell<Option<(DailiesKey, Dailies)>>,
}

type DailiesKey = (Option<Tz>, NaiveDate);

impl Global for ScheduleDriver {}

impl Due {
    pub(crate) fn wanted(&self, cx: &App) -> bool {
        cx.global::<ScheduleDriver>().store.awaits(self)
    }
}

pub(crate) fn unsaved(cx: &App) -> Option<SharedString> {
    cx.global::<ScheduleDriver>()
        .retry
        .as_ref()
        .map(|retry| retry.warning.clone())
}

fn migrating(cx: &App) -> bool {
    cx.try_global::<AccountsStore>()
        .is_some_and(AccountsStore::unmigrated)
}

fn ready(cx: &mut App) -> Result<bool, ScheduleError> {
    if migrating(cx) {
        return Err(ScheduleError::Unread);
    }
    let store = &cx.global::<ScheduleDriver>().store;
    let changed = matches!(
        FileRevision::contents_changed(&store.path, store.revision),
        Ok(true)
    );
    if !store.unread && !changed {
        return Ok(false);
    }
    let store = reopened(store.path.clone());
    let unread = store.unread;
    let scheduler = cx.global_mut::<ScheduleDriver>();
    scheduler.store = store;
    scheduler.retry = None;
    if unread {
        return Err(ScheduleError::Unread);
    }
    let _ = scheduler.wake.try_send(());
    Ok(true)
}

fn reopened(path: PathBuf) -> ScheduleStore {
    match accounts::with_migrated_schedules(&path, || ScheduleStore::open(path.clone())) {
        Ok(store) => store,
        Err(error) => {
            tracing::error!(%error, "the schedules stay unread until accounts.json can be migrated");
            ScheduleStore::unread(path)
        }
    }
}

fn persist_once(cx: &mut App) -> Result<SaveOutcome, ScheduleError> {
    let scheduler = cx.global_mut::<ScheduleDriver>();
    let error = match scheduler.store.save() {
        Ok(outcome) => {
            if outcome == SaveOutcome::Saved {
                scheduler.retry = None;
            }
            return Ok(outcome);
        }
        Err(error) => error,
    };
    let warning = format!("Schedule changes are active but unsaved. {error}. Mira will retry. Quitting now will discard the changes.").into();
    if let Some(retry) = &mut scheduler.retry {
        retry.warning = warning;
    } else {
        tracing::error!(%error, path = %scheduler.store.path.display(), "couldn't save the schedules");
        let task = cx.spawn(async |cx| {
            let mut wait = Duration::from_secs(1);
            loop {
                cx.background_executor().timer(wait).await;
                let retried = cx
                    .update(|cx| edit(cx, |cx| Ok(cx.global::<ScheduleDriver>().retry.is_some())));
                if retried.is_ok() {
                    return;
                }
                wait = (wait * 2).min(Duration::from_secs(60));
            }
        });
        cx.global_mut::<ScheduleDriver>().retry = Some(Retry {
            warning,
            _task: task,
        });
    }
    Err(error)
}

fn edit(
    cx: &mut App,
    change: impl Fn(&mut App) -> Result<bool, ScheduleError>,
) -> Result<(), ScheduleError> {
    loop {
        ready(cx)?;
        if !change(cx)? || persist_once(cx)? == SaveOutcome::Saved {
            return Ok(());
        }
    }
}

impl ScheduleDriver {
    pub(crate) fn open(path: PathBuf, now: impl Fn() -> DateTime<Utc> + 'static) -> Self {
        let (wake, woken) = async_channel::bounded(1);
        Self {
            store: reopened(path),
            now: Box::new(now),
            wake,
            woken,
            retry: None,
            dailies: Cell::new(None),
        }
    }

    pub(crate) fn start(
        self,
        launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
        cx: &mut App,
    ) {
        let woken = self.woken.clone();
        cx.set_global(self);
        let _ = ready(cx);
        cx.observe_global::<AccountsStore>(|cx| {
            let _ = ready(cx);
            if !migrating(cx) {
                let _ = cx.global::<ScheduleDriver>().wake.try_send(());
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Some(_recovery) = cx.update(|cx| {
                cx.try_global::<script_inputs::ScriptInputStore>()?
                    .open_error()?;
                Some(cx.observe_global::<script_inputs::ScriptInputStore>(|cx| {
                    if cx
                        .global::<script_inputs::ScriptInputStore>()
                        .open_error()
                        .is_none()
                    {
                        let _ = cx.global::<ScheduleDriver>().wake.try_send(());
                    }
                }))
            }) {
                if woken.recv().await.is_err() {
                    return;
                }
            }
            loop {
                let wait = cx.update(|cx| evaluate(launch, cx));
                let timer = async {
                    match wait {
                        Some(wait) => cx.background_executor().timer(wait).await,
                        None => future::pending().await,
                    }
                };
                tokio::select! {
                    () = timer => {}
                    woke = woken.recv() => {
                        if woke.is_err() {
                            return;
                        }
                    }
                }
            }
        })
        .detach();
    }
}

pub(crate) fn wake_on_system_changes(cx: &App) {
    let wake = cx.global::<ScheduleDriver>().wake.clone();
    let woken = RcBlock::new(move |_: NonNull<NSNotification>| {
        let _ = wake.try_send(());
    });
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let system = NSNotificationCenter::defaultCenter();
    unsafe {
        workspace.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            None,
            &woken,
        );
        for name in [
            NSSystemClockDidChangeNotification,
            NSSystemTimeZoneDidChangeNotification,
        ] {
            system.addObserverForName_object_queue_usingBlock(Some(name), None, None, &woken);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NextRun {
    At(DateTime<Utc>),
    Paused,
    Overdue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Planned {
    pub(crate) trigger: ScheduleTrigger,
    pub(crate) last: Option<ScheduleOutcome>,
    pub(crate) next: Option<NextRun>,
}

pub(crate) const RECOVERY_WARNING: &str = "Overdue runs may immediately replace active work.";

pub(crate) fn paused_by(cx: &App) -> Option<&script_inputs::RecoveryProblem> {
    let problem = cx
        .try_global::<script_inputs::ScriptInputStore>()?
        .open_error()?;
    (!cx.try_global::<ScheduleDriver>()?
        .store
        .schedules
        .is_empty())
    .then_some(problem)
}

pub(crate) fn planned(setup: SetupId, cx: &App) -> Option<Planned> {
    let scheduler = cx.global::<ScheduleDriver>();
    let schedule = scheduler.store.schedules.get(&setup)?;
    let now = (scheduler.now)();
    let next = if paused_by(cx).is_some() {
        after(schedule.trigger, schedule.through).map(|at| {
            if at <= now {
                NextRun::Overdue
            } else {
                NextRun::Paused
            }
        })
    } else {
        after(schedule.trigger, schedule.through.max(now)).map(NextRun::At)
    };
    Some(Planned {
        trigger: schedule.trigger,
        last: schedule.last,
        next,
    })
}

fn after(trigger: ScheduleTrigger, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match system_zone() {
        Some(zone) => trigger.after(from, &zone),
        None => trigger.after(from, &Local),
    }
}

pub(crate) fn try_save_checked(
    setup: SetupId,
    trigger: ScheduleTrigger,
    overlap: impl Fn(&App) -> Option<String>,
    cx: &mut App,
) -> Result<bool, ScheduleError> {
    if ready(cx)? {
        return Ok(false);
    }
    if let Some(message) = overlap(cx) {
        return Err(ScheduleError::Overlap(message));
    }
    let scheduler = cx.global_mut::<ScheduleDriver>();
    let through = (scheduler.now)();
    let last = scheduler
        .store
        .schedules
        .get(&setup)
        .and_then(|schedule| schedule.last);
    let previous = scheduler.store.schedules.insert(
        setup,
        Schedule {
            trigger,
            through,
            last,
        },
    );
    let _ = scheduler.wake.try_send(());
    if persist_once(cx)? == SaveOutcome::Saved {
        return Ok(true);
    }
    let schedules = &mut cx.global_mut::<ScheduleDriver>().store.schedules;
    match previous {
        Some(schedule) => {
            schedules.insert(setup, schedule);
        }
        None => {
            schedules.remove(&setup);
        }
    }
    let _ = ready(cx);
    Ok(false)
}

#[cfg(test)]
pub(crate) fn nightly() -> ScheduleTrigger {
    ScheduleTrigger::every_day(local("2026-12-10T05:02:00Z".parse().unwrap()).time())
}

#[cfg(test)]
pub(crate) fn save_checked(
    setup: SetupId,
    trigger: ScheduleTrigger,
    overlap: impl Fn(&App) -> Option<String>,
    cx: &mut App,
) -> Result<(), ScheduleError> {
    while !try_save_checked(setup, trigger, &overlap, cx)? {}
    Ok(())
}

#[cfg(test)]
pub(crate) fn save(
    setup: SetupId,
    trigger: ScheduleTrigger,
    cx: &mut App,
) -> Result<(), ScheduleError> {
    save_checked(setup, trigger, |_| None, cx)
}

pub(crate) fn sharing_a_start(setup: SetupId, trigger: ScheduleTrigger, cx: &App) -> Vec<SetupId> {
    let scheduler = cx.global::<ScheduleDriver>();
    let now = (scheduler.now)();
    let zone = system_zone();
    let within = TimeDelta::days(7);
    scheduler
        .store
        .schedules
        .iter()
        .filter(|(other, _)| **other != setup)
        .filter(|(_, schedule)| {
            match &zone {
                Some(zone) => schedule::first_shared(trigger, schedule.trigger, now, within, zone),
                None => schedule::first_shared(trigger, schedule.trigger, now, within, &Local),
            }
            .is_some()
        })
        .map(|(other, _)| *other)
        .collect()
}

pub(crate) fn dailies(cx: &App) -> Dailies {
    let known = &cx.global::<ScheduleDriver>().dailies;
    let (zone, now) = (system_zone(), now(cx));
    let key = (zone, now.with_timezone(&New_York).date_naive());
    if let Some((of, dailies)) = known.get()
        && of == key
    {
        return dailies;
    }
    let dailies = match zone {
        Some(zone) => Dailies::after(now, &zone),
        None => Dailies::after(now, &Local),
    }
    .unwrap_or_default();
    known.set(Some((key, dailies)));
    dailies
}

pub(crate) fn zone() -> Option<&'static str> {
    system_zone().map(|zone| zone.name())
}

pub(crate) fn now(cx: &App) -> DateTime<Utc> {
    (cx.global::<ScheduleDriver>().now)()
}

pub(crate) fn local(at: DateTime<Utc>) -> NaiveDateTime {
    match system_zone() {
        Some(zone) => at.with_timezone(&zone).naive_local(),
        None => at.with_timezone(&Local).naive_local(),
    }
}

pub(crate) fn forget(setup: SetupId, cx: &mut App) -> Result<(), ScheduleError> {
    edit(cx, |cx| {
        let scheduler = cx.global_mut::<ScheduleDriver>();
        let removed = scheduler.store.schedules.remove(&setup).is_some();
        if removed {
            let _ = scheduler.wake.try_send(());
        }
        Ok(removed)
    })
}

// GPUI's macOS timer casts the wait to i64 nanoseconds, so one over about 292 years fires at once.
const LONGEST_WAIT: Duration = Duration::from_secs(365 * 24 * 60 * 60);

fn evaluate(
    launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
    cx: &mut App,
) -> Option<Duration> {
    NSTimeZone::resetSystemTimeZone();
    if ready(cx).is_err() {
        return (!migrating(cx)).then_some(UNREAD_WAIT);
    }
    let scheduler = cx.global_mut::<ScheduleDriver>();
    let now = (scheduler.now)();
    let schedules = &mut scheduler.store.schedules;
    let step = match system_zone() {
        Some(zone) => schedule::step(schedules, now, &zone),
        None => schedule::step(schedules, now, &Local),
    };
    if (step.changed || scheduler.store.converted)
        && matches!(persist_once(cx), Ok(SaveOutcome::ChangedOutside))
    {
        return evaluate(launch, cx);
    }
    for due in step.due {
        cx.spawn(async move |cx| {
            let Some(result) = launch(&due, cx).await else {
                return;
            };
            let _ = cx.update(|cx| {
                edit(cx, |cx| {
                    let store = &mut cx.global_mut::<ScheduleDriver>().store;
                    let awaited = store.awaits(&due);
                    if awaited && let Some(schedule) = store.schedules.get_mut(&due.setup) {
                        schedule.last = Some(ScheduleOutcome { at: due.at, result });
                    }
                    Ok(awaited)
                })
            });
        })
        .detach();
    }
    step.wake
        .map(|at| (at - now).to_std().unwrap_or_default().min(LONGEST_WAIT))
}

fn system_zone() -> Option<Tz> {
    NSTimeZone::systemTimeZone().name().to_string().parse().ok()
}

#[cfg(test)]
mod tests;
