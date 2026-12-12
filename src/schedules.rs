mod schedule;

use std::{
    collections::BTreeMap,
    fs, future, io,
    path::{Path, PathBuf},
    ptr::NonNull,
    time::Duration,
};

use block2::RcBlock;
use chrono::{DateTime, Local, NaiveDateTime, TimeDelta, Utc};
use chrono_tz::Tz;
use gpui::{App, AsyncApp, Global, SharedString, Task};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSSystemClockDidChangeNotification,
    NSSystemTimeZoneDidChangeNotification, NSTimeZone,
};
use serde::{Deserialize, Serialize};

pub(crate) use self::schedule::{Days, Outcome, RunResult, Trigger};
use self::schedule::{Due, Schedule};
use crate::{
    accounts::{Account, Accounts},
    data_file,
    ruffle_view::{self, Attention, Reached, SetupConflicts, SetupStart, Unready, Unstartable},
    script_inputs,
    setups::{Setup, SetupId},
};

struct Store {
    path: PathBuf,
    schedules: BTreeMap<SetupId, Schedule>,
    left_out: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Unsaved {
    #[error("couldn't save the setups' ids: {0}")]
    Ids(String),
    #[error("Couldn't back up unreadable schedules: {0}")]
    Backup(io::Error),
    #[error("{0}")]
    Write(#[from] io::Error),
}

#[derive(Deserialize)]
struct Saved {
    setups: serde_json::Map<String, serde_json::Value>,
}

#[derive(Serialize)]
struct File<'a> {
    setups: &'a BTreeMap<SetupId, Schedule>,
}

impl Store {
    fn open(path: PathBuf) -> Self {
        let mut store = Self {
            path,
            schedules: BTreeMap::new(),
            left_out: false,
        };
        match fs::read(&store.path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(saved) => {
                    for (key, entry) in saved.setups {
                        match read_entry(&key, entry) {
                            Ok((setup, schedule)) => {
                                store.schedules.insert(setup, schedule);
                            }
                            Err(error) => {
                                tracing::warn!(%error, key, "left out a schedule that couldn't be read");
                                store.left_out = true;
                            }
                        }
                    }
                }
                Err(error) => data_file::set_aside(&store.path, &error),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => data_file::set_aside(&store.path, &error),
        }
        store
    }

    fn save(&mut self) -> Result<(), Unsaved> {
        if self.left_out {
            let backup = data_file::copy_aside(&self.path).map_err(Unsaved::Backup)?;
            tracing::warn!(backup = %backup.display(), "kept a copy of the schedules that couldn't be read");
            self.left_out = false;
        }
        let file = File {
            setups: &self.schedules,
        };
        Ok(data_file::write_json(&self.path, &file)?)
    }

    fn awaits(&self, due: &Due) -> bool {
        self.schedules
            .get(&due.setup)
            .is_some_and(|schedule| schedule.through == due.at)
    }
}

fn read_entry(key: &str, entry: serde_json::Value) -> anyhow::Result<(SetupId, Schedule)> {
    let setup: SetupId = serde_json::from_str(key)?;
    anyhow::ensure!(
        serde_json::to_string(&setup)? == key,
        "its key isn't a setup's id as Mira writes it"
    );
    anyhow::ensure!(
        entry.get("enabled") != Some(&serde_json::Value::Bool(false)),
        "it was switched off"
    );
    Ok((setup, Schedule::deserialize(entry)?))
}

struct Retry {
    warning: SharedString,
    _task: Task<()>,
}

pub(crate) struct Scheduler {
    store: Store,
    accounts: PathBuf,
    now: Box<dyn Fn() -> DateTime<Utc>>,
    wake: async_channel::Sender<()>,
    retry: Option<Retry>,
}

impl Global for Scheduler {}

pub(crate) fn unsaved(cx: &App) -> Option<SharedString> {
    cx.global::<Scheduler>()
        .retry
        .as_ref()
        .map(|retry| retry.warning.clone())
}

fn persist(cx: &mut App) -> Result<(), Unsaved> {
    let scheduler = cx.global_mut::<Scheduler>();
    let Err(error) = scheduler.store.save() else {
        scheduler.retry = None;
        return Ok(());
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
                if cx.update(persist).is_ok() {
                    return;
                }
                wait = (wait * 2).min(Duration::from_secs(60));
            }
        });
        cx.global_mut::<Scheduler>().retry = Some(Retry {
            warning,
            _task: task,
        });
    }
    Err(error)
}

pub(crate) fn init(
    path: PathBuf,
    accounts: PathBuf,
    now: impl Fn() -> DateTime<Utc> + 'static,
    cx: &mut App,
) {
    let (wake, woken) = async_channel::bounded(1);
    cx.set_global(Scheduler {
        store: Store::open(path),
        accounts,
        now: Box::new(now),
        wake,
        retry: None,
    });
    cx.spawn(async move |cx| {
        loop {
            let wait = cx.update(evaluate);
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
    let wake = cx.global::<Scheduler>().wake.clone();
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
pub(crate) struct Planned {
    pub(crate) trigger: Trigger,
    pub(crate) last: Option<Outcome>,
    pub(crate) next: Option<DateTime<Utc>>,
}

pub(crate) fn planned(setup: SetupId, cx: &App) -> Option<Planned> {
    let scheduler = cx.global::<Scheduler>();
    let schedule = scheduler.store.schedules.get(&setup)?;
    Some(Planned {
        trigger: schedule.trigger,
        last: schedule.last,
        next: after(schedule.trigger, schedule.through.max((scheduler.now)())),
    })
}

pub(crate) fn next(trigger: Trigger, cx: &App) -> Option<DateTime<Utc>> {
    after(trigger, now(cx))
}

fn after(trigger: Trigger, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match system_zone() {
        Some(zone) => trigger.after(from, &zone),
        None => trigger.after(from, &Local),
    }
}

pub(crate) fn save(setup: SetupId, trigger: Trigger, cx: &mut App) -> Result<(), Unsaved> {
    let scheduler = cx.global_mut::<Scheduler>();
    Accounts::open(scheduler.accounts.clone())
        .and_then(|mut accounts| accounts.save_setup_ids().map_err(|error| error.to_string()))
        .map_err(Unsaved::Ids)?;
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
    persist(cx)
}

pub(crate) fn sharing_a_start(setup: SetupId, trigger: Trigger, cx: &App) -> Vec<SetupId> {
    let scheduler = cx.global::<Scheduler>();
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

pub(crate) fn now(cx: &App) -> DateTime<Utc> {
    (cx.global::<Scheduler>().now)()
}

pub(crate) fn local(at: DateTime<Utc>) -> NaiveDateTime {
    match system_zone() {
        Some(zone) => at.with_timezone(&zone).naive_local(),
        None => at.with_timezone(&Local).naive_local(),
    }
}

pub(crate) fn forget(setup: SetupId, cx: &mut App) -> Result<(), Unsaved> {
    let scheduler = cx.global_mut::<Scheduler>();
    if scheduler.store.schedules.remove(&setup).is_none() {
        return Ok(());
    }
    let _ = scheduler.wake.try_send(());
    persist(cx)
}

// GPUI's macOS timer casts the wait to i64 nanoseconds, so one over about 292 years fires at once.
const LONGEST_WAIT: Duration = Duration::from_secs(365 * 24 * 60 * 60);

fn evaluate(cx: &mut App) -> Option<Duration> {
    let scheduler = cx.global_mut::<Scheduler>();
    let now = (scheduler.now)();
    let schedules = &mut scheduler.store.schedules;
    NSTimeZone::resetSystemTimeZone();
    let step = match system_zone() {
        Some(zone) => schedule::step(schedules, now, &zone),
        None => schedule::step(schedules, now, &Local),
    };
    let accounts = scheduler.accounts.clone();
    if step.changed {
        let _ = persist(cx);
    }
    for due in step.due {
        fire(due, accounts.clone(), cx);
    }
    step.wake
        .map(|at| (at - now).to_std().unwrap_or_default().min(LONGEST_WAIT))
}

fn system_zone() -> Option<Tz> {
    NSTimeZone::systemTimeZone().name().to_string().parse().ok()
}

fn fire(due: Due, accounts: PathBuf, cx: &mut App) {
    cx.spawn(async move |cx| {
        let Some(result) = start(&due, &accounts, cx).await else {
            return;
        };
        cx.update(|cx| {
            let store = &mut cx.global_mut::<Scheduler>().store;
            if store.awaits(&due)
                && let Some(schedule) = store.schedules.get_mut(&due.setup)
            {
                schedule.last = Some(Outcome { at: due.at, result });
                let _ = persist(cx);
            }
        });
    })
    .detach();
}

async fn start(due: &Due, accounts: &Path, cx: &mut AsyncApp) -> Option<RunResult> {
    let started = start_as_saved(
        accounts,
        Request {
            setup: SavedSetup::Id(due.setup),
            start: SetupStart::Fresh,
            conflicts: SetupConflicts::Replace,
            attention: Attention::Background,
            script: None,
        },
        |cx| cx.global::<Scheduler>().store.awaits(due),
        cx,
    )
    .await;
    Some(match started {
        Ok(reached) => {
            if reached.await {
                RunResult::Started
            } else {
                RunResult::Unavailable
            }
        }
        Err(Unstarted::Withdrawn) => return None,
        Err(Unstarted::Unreadable) => RunResult::AccountsUnreadable,
        Err(Unstarted::Gone) => RunResult::NoSetup,
        Err(Unstarted::NoScript) => RunResult::NoScript,
        Err(Unstarted::PlayersFailed) => RunResult::Unavailable,
        Err(Unstarted::Unready(Unready::Broken)) => RunResult::ScriptBroken,
        Err(Unstarted::Unready(Unready::Inputs)) => RunResult::NeedsInputs,
        Err(Unstarted::InputsUnreadable) => RunResult::InputsUnreadable,
        Err(Unstarted::Conflicts(_)) => {
            unreachable!("a start that replaces conflicts never refuses over them")
        }
    })
}

pub(crate) enum Unstarted {
    Withdrawn,
    Unreadable,
    Gone,
    NoScript,
    PlayersFailed,
    Unready(Unready),
    Conflicts(Vec<Account>),
    InputsUnreadable,
}

enum Step {
    Read(PathBuf),
    Started(Reached),
}

#[derive(Clone, Copy)]
pub(crate) enum SavedSetup<'a> {
    Id(SetupId),
    Displayed { id: SetupId, name: &'a str },
}

impl SavedSetup<'_> {
    pub(crate) fn of(self, accounts: &Accounts) -> Option<&Setup> {
        match self {
            SavedSetup::Id(id) => accounts.setup(id),
            SavedSetup::Displayed { id, name } => accounts
                .setup(id)
                .filter(|setup| accounts.setup_ids_saved() && setup.name == name),
        }
    }
}

pub(crate) struct Request<'a> {
    pub(crate) setup: SavedSetup<'a>,
    pub(crate) start: SetupStart,
    pub(crate) conflicts: SetupConflicts,
    pub(crate) attention: Attention,
    pub(crate) script: Option<Chosen>,
}

type KeepScript = Box<dyn FnOnce(&Accounts, &mut App) -> bool>;

pub(crate) struct Chosen {
    pub(crate) script: PathBuf,
    pub(crate) keep: KeepScript,
}

pub(crate) async fn start_as_saved(
    accounts: &Path,
    request: Request<'_>,
    wanted: impl Fn(&App) -> bool,
    cx: &mut AsyncApp,
) -> Result<Reached, Unstarted> {
    let Request {
        setup,
        start,
        conflicts,
        attention,
        script: chosen,
    } = request;
    if !cx.update(|cx| wanted(cx)) {
        return Err(Unstarted::Withdrawn);
    }
    let (chosen, mut keep) = chosen.map(|chosen| (chosen.script, chosen.keep)).unzip();
    let mut read = None;
    loop {
        let openings = cx.update(|cx| {
            cx.try_global::<ruffle_view::SetupRuns>()
                .map(|runs| runs.openings())
        });
        let saved = Accounts::for_launch(accounts, cx).await;
        let step = cx.update(|cx| {
            if !wanted(cx) {
                return Err(Unstarted::Withdrawn);
            }
            let accounts = saved
                .map_err(|error| {
                    tracing::error!(%error, "couldn't read the saved setups");
                    Unstarted::Unreadable
                })?
                .ok_or(Unstarted::Gone)?;
            let mut setup = setup.of(&accounts).ok_or(Unstarted::Gone)?.clone();
            let opening = openings
                .and_then(|pending| pending.get(&setup.id()).cloned())
                .or_else(|| ruffle_view::join_saved_setup(setup.id(), cx));
            if let Some(opening) = opening {
                return Ok(Step::Started(opening.join(attention, cx)));
            }
            if let Some(chosen) = &chosen {
                setup.script = Some(chosen.clone());
            }
            let script = setup.script.clone().ok_or(Unstarted::NoScript)?;
            let Some((_, inputs)) = read.as_ref().filter(|(of, _)| *of == script) else {
                return Ok(Step::Read(script));
            };
            ruffle_view::ready_to_run(inputs, &script_inputs::saved(&script, cx))
                .map_err(Unstarted::Unready)?;
            let work = ruffle_view::prepare_saved_setup(&setup, &accounts, start, conflicts, cx)
                .map_err(|unstartable| match unstartable {
                    Unstartable::NoScript => Unstarted::NoScript,
                    Unstartable::PlayersFailed => Unstarted::PlayersFailed,
                    Unstartable::Conflicts(accounts) => Unstarted::Conflicts(accounts),
                    Unstartable::InputsUnreadable => Unstarted::InputsUnreadable,
                })?;
            if keep.take().is_some_and(|keep| !keep(&accounts, cx)) {
                return Err(Unstarted::Withdrawn);
            }
            Ok(Step::Started(ruffle_view::begin_saved_setup(
                work, attention, cx,
            )))
        })?;
        match step {
            Step::Read(script) => {
                let inputs = cx
                    .update(|cx| ruffle_view::read_inputs_for_start(script.clone(), cx))
                    .await;
                read = Some((script, inputs));
            }
            Step::Started(reached) => return Ok(reached),
        }
    }
}

#[cfg(test)]
mod tests;
