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

pub(crate) use self::schedule::{Days, RunResult, ScheduleOutcome, ScheduleTrigger};
use self::schedule::{Due, Schedule};
use crate::{
    accounts::{Accounts, setups::SetupId},
    data_file, script_inputs,
    tabs::{
        launches::Attention,
        setup::{
            self, Conflicts, DispatchOutcome, SavedSetup, SetupLaunchRequest, StartMode, Unstarted,
        },
    },
};

struct ScheduleStore {
    path: PathBuf,
    schedules: BTreeMap<SetupId, Schedule>,
    left_out: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScheduleError {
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

impl ScheduleStore {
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

    fn save(&mut self) -> Result<(), ScheduleError> {
        if self.left_out {
            let backup = data_file::copy_aside(&self.path).map_err(ScheduleError::Backup)?;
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

pub(crate) struct ScheduleDriver {
    store: ScheduleStore,
    accounts: PathBuf,
    now: Box<dyn Fn() -> DateTime<Utc>>,
    wake: async_channel::Sender<()>,
    woken: async_channel::Receiver<()>,
    retry: Option<Retry>,
}

impl Global for ScheduleDriver {}

pub(crate) fn unsaved(cx: &App) -> Option<SharedString> {
    cx.global::<ScheduleDriver>()
        .retry
        .as_ref()
        .map(|retry| retry.warning.clone())
}

fn persist(cx: &mut App) -> Result<(), ScheduleError> {
    let scheduler = cx.global_mut::<ScheduleDriver>();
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
        cx.global_mut::<ScheduleDriver>().retry = Some(Retry {
            warning,
            _task: task,
        });
    }
    Err(error)
}

impl ScheduleDriver {
    pub(crate) fn open(
        path: PathBuf,
        accounts: PathBuf,
        now: impl Fn() -> DateTime<Utc> + 'static,
    ) -> Self {
        let (wake, woken) = async_channel::bounded(1);
        Self {
            store: ScheduleStore::open(path),
            accounts,
            now: Box::new(now),
            wake,
            woken,
            retry: None,
        }
    }

    pub(crate) fn start(self, cx: &mut App) {
        let woken = self.woken.clone();
        cx.set_global(self);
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
}

#[cfg(test)]
pub(crate) fn init(
    path: PathBuf,
    accounts: PathBuf,
    now: impl Fn() -> DateTime<Utc> + 'static,
    cx: &mut App,
) {
    ScheduleDriver::open(path, accounts, now).start(cx);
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

pub(crate) fn next(trigger: ScheduleTrigger, cx: &App) -> Option<DateTime<Utc>> {
    after(trigger, now(cx))
}

fn after(trigger: ScheduleTrigger, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match system_zone() {
        Some(zone) => trigger.after(from, &zone),
        None => trigger.after(from, &Local),
    }
}

pub(crate) fn save(
    setup: SetupId,
    trigger: ScheduleTrigger,
    cx: &mut App,
) -> Result<(), ScheduleError> {
    let scheduler = cx.global_mut::<ScheduleDriver>();
    Accounts::open(scheduler.accounts.clone())
        .and_then(|mut accounts| accounts.save_setup_ids().map_err(|error| error.to_string()))
        .map_err(ScheduleError::Ids)?;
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
    let scheduler = cx.global_mut::<ScheduleDriver>();
    if scheduler.store.schedules.remove(&setup).is_none() {
        return Ok(());
    }
    let _ = scheduler.wake.try_send(());
    persist(cx)
}

// GPUI's macOS timer casts the wait to i64 nanoseconds, so one over about 292 years fires at once.
const LONGEST_WAIT: Duration = Duration::from_secs(365 * 24 * 60 * 60);

fn evaluate(cx: &mut App) -> Option<Duration> {
    let scheduler = cx.global_mut::<ScheduleDriver>();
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
            let store = &mut cx.global_mut::<ScheduleDriver>().store;
            if store.awaits(&due)
                && let Some(schedule) = store.schedules.get_mut(&due.setup)
            {
                schedule.last = Some(ScheduleOutcome { at: due.at, result });
                let _ = persist(cx);
            }
        });
    })
    .detach();
}

async fn start(due: &Due, accounts: &Path, cx: &mut AsyncApp) -> Option<RunResult> {
    let started = setup::start_as_saved(
        accounts,
        SetupLaunchRequest {
            setup: SavedSetup::Id(due.setup),
            start: StartMode::Fresh,
            conflicts: Conflicts::Replace,
            attention: Attention::Background,
            script: None,
        },
        |cx| cx.global::<ScheduleDriver>().store.awaits(due),
        cx,
    )
    .await;
    Some(match started {
        Ok(dispatch) => match dispatch.await {
            DispatchOutcome::Reached => RunResult::Started,
            DispatchOutcome::Unreached => RunResult::Unavailable,
        },
        Err(Unstarted::Withdrawn) => return None,
        Err(Unstarted::Unreadable) => RunResult::AccountsUnreadable,
        Err(Unstarted::Gone) => RunResult::NoSetup,
        Err(Unstarted::NoScript) => RunResult::NoScript,
        Err(Unstarted::PlayersFailed) => RunResult::Unavailable,
        Err(Unstarted::DotnetUnavailable(_)) => RunResult::DotnetUnavailable,
        Err(Unstarted::ScriptBroken(_)) => RunResult::ScriptBroken,
        Err(Unstarted::NeedsInputs(_)) => RunResult::NeedsInputs,
        Err(Unstarted::InputsUnreadable(_)) => RunResult::InputsUnreadable,
        Err(Unstarted::Conflicts(_)) => {
            unreachable!("a start that replaces conflicts never refuses over them")
        }
    })
}

#[cfg(test)]
mod tests;
