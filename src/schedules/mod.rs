mod schedule;

use std::{
    collections::BTreeMap,
    future, io, iter,
    path::{Path, PathBuf},
    ptr::NonNull,
    time::Duration,
};

use block2::RcBlock;
use chrono::{
    DateTime, Datelike as _, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone,
    Timelike as _, Utc, WeekdaySet,
};
use chrono_tz::{America::New_York, Tz};
use gpui::{App, AsyncApp, BorrowAppContext as _, Global, SharedString, Task};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSSystemClockDidChangeNotification,
    NSSystemTimeZoneDidChangeNotification, NSTimeZone,
};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{
        IntoDeserializer as _,
        value::{Error, StrDeserializer},
    },
};

use self::schedule::Schedule;
pub(crate) use self::schedule::{Days, Due, RunResult, ScheduleOutcome, ScheduleTrigger};
use crate::{
    accounts::{self, AccountsStore, LoadedAccounts, setups::SetupId},
    data_file::{self, FileRevision},
    script_inputs,
};

const UNREAD_WAIT: Duration = Duration::from_secs(60);

struct ScheduleStore {
    path: PathBuf,
    schedules: BTreeMap<SetupId, Schedule>,
    revision: Option<FileRevision>,
    converted: bool,
    left_out: bool,
    incomplete: bool,
    read_error: Option<io::ErrorKind>,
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
    #[error("Mira can't read this version of schedules.json. Update Mira to change schedules.")]
    Unsupported,
    #[error(
        "Mira can't read schedules.json, so it can't change schedules. Check the file's permissions, then try again."
    )]
    Unread,
    #[error(
        "Mira couldn't back up the schedules it can't read, so nothing was saved. Check disk space and permissions."
    )]
    Backup(#[source] io::Error),
    #[error("{0}")]
    Write(#[from] io::Error),
}

impl ScheduleError {
    pub(crate) fn retries(&self) -> bool {
        matches!(self, Self::Backup(_) | Self::Write(_))
    }
}

#[derive(Deserialize)]
struct SavedSchedule {
    trigger: SavedTrigger,
    through: DateTime<Utc>,
    #[serde(default, deserialize_with = "readable")]
    last: Option<ScheduleOutcome>,
}

fn readable<'de, D: Deserializer<'de>>(saved: D) -> Result<Option<ScheduleOutcome>, D::Error> {
    Ok(ScheduleOutcome::deserialize(serde_json::Value::deserialize(saved)?).ok())
}

enum SavedTrigger {
    Fixed(ScheduleTrigger),
    Daily(SavedDaily),
    Reset { days: Days },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedDaily {
    at: NaiveTime,
    days: Days,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedReset {
    #[serde(default)]
    days: Days,
}

impl<'de> Deserialize<'de> for SavedTrigger {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        match map.remove("kind") {
            None => ScheduleTrigger::deserialize(serde_json::Value::Object(map))
                .map(Self::Fixed)
                .map_err(serde::de::Error::custom),
            Some(serde_json::Value::String(kind)) if kind == "daily" => {
                SavedDaily::deserialize(serde_json::Value::Object(map))
                    .map(Self::Daily)
                    .map_err(serde::de::Error::custom)
            }
            Some(serde_json::Value::String(kind)) if kind == "reset" => {
                SavedReset::deserialize(serde_json::Value::Object(map))
                    .map(|reset| Self::Reset { days: reset.days })
                    .map_err(serde::de::Error::custom)
            }
            Some(_) => Err(serde::de::Error::custom("unknown schedule kind")),
        }
    }
}

impl SavedSchedule {
    fn load(self, now: DateTime<Utc>, local: &impl TimeZone) -> (Schedule, bool) {
        let (trigger, through, converted) = match self.trigger {
            SavedTrigger::Fixed(trigger) => (trigger, self.through, false),
            SavedTrigger::Daily(daily) => {
                let at = daily.at.with_nanosecond(0).unwrap_or(daily.at);
                let trigger = ScheduleTrigger {
                    at,
                    days: daily.days,
                };
                let mut through = self.through;
                if at != daily.at
                    && let Some(raw_next) = (ScheduleTrigger {
                        at: daily.at,
                        days: daily.days,
                    })
                    .after(self.through, local)
                    && let Some(slot) =
                        trigger.on(raw_next.with_timezone(local).date_naive(), local)
                    && slot <= self.through
                {
                    through = slot
                        .checked_sub_signed(TimeDelta::seconds(1))
                        .unwrap_or(self.through);
                }
                (trigger, through, at != daily.at)
            }
            SavedTrigger::Reset { days } => {
                let next_reset =
                    next_ny_midnight_after(now).and_then(|at| at.checked_add_signed(RESET_MARGIN));
                let at = next_reset
                    .map(|at| at.with_timezone(local).time())
                    .unwrap_or_default();
                let trigger = ScheduleTrigger { at, days };
                let through = reset_through(trigger, next_reset, self.through, now, local);
                (trigger, through, true)
            }
        };
        (
            Schedule {
                trigger,
                through,
                last: self.last,
            },
            converted,
        )
    }
}

const RESET_MARGIN: TimeDelta = TimeDelta::minutes(2);

fn next_ny_midnight_after(from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    ScheduleTrigger::every_day(NaiveTime::MIN).after(from, &New_York)
}

fn legacy_reset_after(
    days: WeekdaySet,
    from: DateTime<Utc>,
    local: &impl TimeZone,
) -> Option<DateTime<Utc>> {
    let start = from
        .checked_sub_signed(RESET_MARGIN)
        .unwrap_or(DateTime::<Utc>::MIN_UTC);
    iter::successors(next_ny_midnight_after(start), |at| {
        next_ny_midnight_after(*at)
    })
    .filter_map(|at| at.checked_add_signed(RESET_MARGIN))
    .find(|at| days.contains(at.with_timezone(local).weekday()))
}

fn reset_through(
    trigger: ScheduleTrigger,
    next_reset: Option<DateTime<Utc>>,
    through: DateTime<Utc>,
    now: DateTime<Utc>,
    local: &impl TimeZone,
) -> DateTime<Utc> {
    let (Some(first), Some(next_reset)) = (
        legacy_reset_after(trigger.days.set(), through, local),
        next_reset,
    ) else {
        return through;
    };
    let floor = through.max(now);
    if through <= now && first < next_reset {
        if trigger
            .after(now, local)
            .is_some_and(|slot| next_reset - slot > TimeDelta::hours(12))
        {
            return floor;
        }
        return trigger
            .latest(now, local)
            .filter(|at| *at <= through)
            .and_then(|at| at.checked_sub_signed(TimeDelta::seconds(1)))
            .unwrap_or(through);
    }
    let next_after_floor =
        next_ny_midnight_after(floor).and_then(|at| at.checked_add_signed(RESET_MARGIN));
    iter::successors(
        first.with_timezone(local).date_naive().pred_opt(),
        NaiveDate::pred_opt,
    )
    .take(14)
    .find_map(|day| trigger.on(day, local))
    .filter(|prev| next_after_floor.is_some_and(|next| *prev < next))
    .map_or(floor, |prev| floor.max(prev))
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
            converted: false,
            left_out: false,
            incomplete: false,
            read_error: Some(io::ErrorKind::Other),
        }
    }

    fn open(path: PathBuf, now: DateTime<Utc>) -> Self {
        let mut store = Self::unread(path);
        store.read_error = None;
        store.revision = FileRevision::of(&store.path).ok().flatten();
        match accounts::read_schedules(&store.path) {
            Ok(Some(setups)) => {
                let zone = system_zone();
                for (key, entry) in setups {
                    match read_entry(&key, entry) {
                        Ok((setup, schedule)) => {
                            let (schedule, converted) = match &zone {
                                Some(zone) => schedule.load(now, zone),
                                None => schedule.load(now, &Local),
                            };
                            store.converted |= converted;
                            store.schedules.insert(setup, schedule);
                        }
                        Err(error) => {
                            tracing::warn!(%error, key, "left out a schedule that couldn't be read");
                            store.left_out = true;
                            store.incomplete = true;
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(error) if data_file::is_damaged(&error) => {
                if data_file::set_aside(&store.path, &error) {
                    store.revision = None;
                    store.incomplete = true;
                } else {
                    store.read_error = Some(error.kind());
                }
            }
            Err(error) => {
                tracing::error!(%error, path = %store.path.display(), "couldn't read the schedules");
                store.read_error = Some(error.kind());
            }
        }
        store
    }

    fn ensure_readable(&self) -> Result<(), ScheduleError> {
        match self.read_error {
            None => Ok(()),
            Some(io::ErrorKind::Unsupported) => Err(ScheduleError::Unsupported),
            Some(_) => Err(ScheduleError::Unread),
        }
    }

    fn save(&mut self) -> Result<SaveOutcome, ScheduleError> {
        self.ensure_readable()?;
        accounts::with_schedule_lock(|| {
            if FileRevision::contents_changed(&self.path, self.revision)? {
                return Ok(SaveOutcome::ChangedOutside);
            }
            if self.left_out {
                let backup = data_file::copy_aside(&self.path)
                    .inspect_err(|error| tracing::error!(%error, "couldn't back up the schedules"))
                    .map_err(ScheduleError::Backup)?;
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

fn read_entry(key: &str, entry: serde_json::Value) -> anyhow::Result<(SetupId, SavedSchedule)> {
    let setup = SetupId::deserialize(key.into_deserializer() as StrDeserializer<Error>)?;
    anyhow::ensure!(
        serde_json::to_value(setup)? == key,
        "its key isn't a setup's id as Mira writes it"
    );
    anyhow::ensure!(
        entry.get("enabled") != Some(&serde_json::Value::Bool(false)),
        "it was switched off"
    );
    Ok((setup, SavedSchedule::deserialize(entry)?))
}

struct Retry {
    warning: SharedString,
    _task: Task<()>,
}

pub(crate) struct LoadedSchedules {
    store: ScheduleStore,
    unsaved: Option<ScheduleError>,
}

pub(crate) fn load_with_accounts(data: &Path) -> (LoadedAccounts, LoadedSchedules) {
    loop {
        let (accounts, schedules) =
            AccountsStore::load_with_schedules(data, |path| ScheduleStore::open(path, Utc::now()));
        let mut store =
            schedules.unwrap_or_else(|| ScheduleStore::unread(data.join("schedules.json")));
        let unsaved = if store.converted {
            match store.save() {
                Ok(SaveOutcome::ChangedOutside) => continue,
                Ok(SaveOutcome::Saved) => None,
                Err(error) => {
                    store.converted = false;
                    Some(error)
                }
            }
        } else {
            None
        };
        return (accounts, LoadedSchedules { store, unsaved });
    }
}

pub(crate) struct ScheduleDriver {
    store: ScheduleStore,
    now: Box<dyn Fn() -> DateTime<Utc>>,
    wake: async_channel::Sender<()>,
    woken: async_channel::Receiver<()>,
    retry: Option<Retry>,
}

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

fn retry_after_unread(cx: &App) -> Option<Duration> {
    (!migrating(cx)).then_some(UNREAD_WAIT)
}

fn ready(cx: &mut App) -> Result<bool, ScheduleError> {
    if migrating(cx) {
        return Err(ScheduleError::Unread);
    }
    let scheduler = cx.global::<ScheduleDriver>();
    let store = &scheduler.store;
    let changed = matches!(
        FileRevision::contents_changed(&store.path, store.revision),
        Ok(true)
    );
    if store.read_error.is_none() && !changed {
        return Ok(false);
    }
    reload(cx.global_mut::<ScheduleDriver>())?;
    Ok(true)
}

fn reload(scheduler: &mut ScheduleDriver) -> Result<(), ScheduleError> {
    scheduler.store = reopened(scheduler.store.path.clone(), (scheduler.now)());
    scheduler.retry = None;
    scheduler.store.ensure_readable()?;
    let _ = scheduler.wake.try_send(());
    Ok(())
}

fn reopened(path: PathBuf, now: DateTime<Utc>) -> ScheduleStore {
    match accounts::with_migrated_schedules(&path, || ScheduleStore::open(path.clone(), now)) {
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
            match outcome {
                SaveOutcome::Saved => scheduler.retry = None,
                SaveOutcome::ChangedOutside => reload(scheduler)?,
            }
            return Ok(outcome);
        }
        Err(error) => error,
    };
    cx.update_global::<ScheduleDriver, _>(|driver, cx| driver.retry_save(&error, cx));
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
    #[cfg(test)]
    pub(crate) fn open(path: PathBuf, now: impl Fn() -> DateTime<Utc> + 'static) -> Self {
        Self::new(reopened(path, now()), now)
    }

    pub(crate) fn from_loaded(loaded: LoadedSchedules, cx: &App) -> Self {
        let mut driver = Self::new(loaded.store, Utc::now);
        if let Some(error) = loaded.unsaved {
            driver.retry_save(&error, cx);
        }
        driver
    }

    fn new(store: ScheduleStore, now: impl Fn() -> DateTime<Utc> + 'static) -> Self {
        let (wake, woken) = async_channel::bounded(1);
        Self {
            store,
            now: Box::new(now),
            wake,
            woken,
            retry: None,
        }
    }

    fn retry_save(&mut self, error: &ScheduleError, cx: &App) {
        let warning = "Mira couldn't save the schedules. Check disk space and permissions. Your changes are lost if you quit before Mira saves them.".into();
        if let Some(retry) = &mut self.retry {
            retry.warning = warning;
            return;
        }
        tracing::error!(%error, path = %self.store.path.display(), "couldn't save the schedules");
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
        self.retry = Some(Retry {
            warning,
            _task: task,
        });
    }

    pub(crate) fn start(
        self,
        launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
        cx: &mut App,
    ) {
        let unread = self.store.read_error.is_some();
        cx.set_global(self);
        run(launch, FirstWait::Evaluate { unread }, cx);
    }

    pub(crate) fn start_reporting(
        self,
        launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
        on_initial_due: impl FnOnce(Option<&[Due]>, &mut App),
        cx: &mut App,
    ) {
        let unread = self.store.read_error.is_some();
        cx.set_global(self);
        let unreliable = unread
            || AccountsStore::read(cx).open_error().is_some()
            || cx
                .try_global::<script_inputs::ScriptInputStore>()
                .is_some_and(|inputs| inputs.open_error().is_some());
        let Some(evaluated) = (!unreliable).then(|| take_due(cx)).flatten() else {
            on_initial_due(None, cx);
            return run(launch, FirstWait::Evaluate { unread }, cx);
        };
        on_initial_due((!evaluated.incomplete).then_some(&*evaluated.due), cx);
        let wait = evaluated.dispatch(launch, cx);
        run(launch, FirstWait::Evaluated(wait), cx);
    }
}

enum FirstWait {
    Evaluate { unread: bool },
    Evaluated(Option<Duration>),
}

fn run(
    launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
    first: FirstWait,
    cx: &mut App,
) {
    let woken = cx.global::<ScheduleDriver>().woken.clone();
    let (mut unread_on_open, mut evaluated) = match first {
        FirstWait::Evaluate { unread } => (unread, None),
        FirstWait::Evaluated(wait) => (false, Some(wait)),
    };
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
            if !unread_on_open {
                persist_converted(cx);
            }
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
            unread_on_open = false;
        }
        loop {
            let wait = if let Some(wait) = evaluated.take() {
                wait
            } else if unread_on_open {
                unread_on_open = false;
                cx.update(|cx| retry_after_unread(cx))
            } else {
                cx.update(|cx| evaluate(launch, cx))
            };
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

const MISSED_RUNS: &str =
    "Once it's fixed, missed runs start right away and stop whatever their accounts are running.";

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

pub(crate) fn missed_runs(cx: &App) -> Option<&'static str> {
    paused_by(cx)?;
    let schedules = &cx.global::<ScheduleDriver>().store.schedules;
    schedules
        .keys()
        .filter_map(|setup| planned(*setup, cx)?.next)
        .any(|next| next == NextRun::Overdue)
        .then_some(MISSED_RUNS)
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
    scheduler.store.schedules.insert(
        setup,
        Schedule {
            trigger,
            through,
            last,
        },
    );
    let _ = scheduler.wake.try_send(());
    Ok(persist_once(cx)? == SaveOutcome::Saved)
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

pub(crate) fn refresh_time(cx: &App) -> NaiveTime {
    next_ny_midnight_after(now(cx))
        .map(|at| local(at).time())
        .unwrap_or_default()
}

pub(crate) fn default_start(cx: &App) -> NaiveTime {
    start_after_refresh(refresh_time(cx))
}

pub(crate) fn until_next_refresh(cx: &App) -> Option<Duration> {
    let now = now(cx);
    let next = next_ny_midnight_after(now)?;
    Some(
        (next - now)
            .to_std()
            .unwrap_or_default()
            .max(Duration::from_secs(1))
            .min(LONGEST_WAIT),
    )
}

fn start_after_refresh(refresh: NaiveTime) -> NaiveTime {
    refresh + TimeDelta::minutes(5)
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

fn persist_converted(cx: &mut App) {
    NSTimeZone::resetSystemTimeZone();
    let _ = edit(cx, |cx| Ok(cx.global::<ScheduleDriver>().store.converted));
}

fn evaluate(
    launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
    cx: &mut App,
) -> Option<Duration> {
    match take_due(cx) {
        Some(evaluated) => evaluated.dispatch(launch, cx),
        None => retry_after_unread(cx),
    }
}

struct Evaluated {
    due: Vec<Due>,
    incomplete: bool,
    wait: Option<Duration>,
}

fn take_due(cx: &mut App) -> Option<Evaluated> {
    NSTimeZone::resetSystemTimeZone();
    ready(cx).ok()?;
    loop {
        let scheduler = cx.global_mut::<ScheduleDriver>();
        let now = (scheduler.now)();
        let incomplete = scheduler.store.incomplete;
        let schedules = &mut scheduler.store.schedules;
        let step = match system_zone() {
            Some(zone) => schedule::step(schedules, now, &zone),
            None => schedule::step(schedules, now, &Local),
        };
        if step.changed || scheduler.store.converted {
            match persist_once(cx) {
                Ok(SaveOutcome::ChangedOutside) => continue,
                Err(error) if !error.retries() => return None,
                _ => {}
            }
        }
        return Some(Evaluated {
            due: step.due,
            incomplete,
            wait: step
                .wake
                .map(|at| (at - now).to_std().unwrap_or_default().min(LONGEST_WAIT)),
        });
    }
}

impl Evaluated {
    fn dispatch(
        self,
        launch: impl AsyncFn(&Due, &mut AsyncApp) -> Option<RunResult> + Copy + 'static,
        cx: &mut App,
    ) -> Option<Duration> {
        for due in self.due {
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
        self.wait
    }
}

fn system_zone() -> Option<Tz> {
    NSTimeZone::systemTimeZone().name().to_string().parse().ok()
}

#[cfg(test)]
mod tests;
