mod schedule;

use std::{
    collections::{BTreeMap, HashSet},
    fs, future, io,
    path::{Path, PathBuf},
    ptr::NonNull,
    time::Duration,
};

use block2::RcBlock;
use chrono::{DateTime, Local, NaiveDateTime, NaiveTime, TimeDelta, Utc};
use chrono_tz::Tz;
use gpui::{App, AsyncApp, Global, Task};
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
    ruffle_view::{self, Attention, SetupConflicts, SetupStart, Unready, Unstartable},
    script_inputs,
    setups::{Setup, SetupId},
};

struct Store {
    path: PathBuf,
    schedules: BTreeMap<SetupId, Schedule>,
    starting: HashSet<SetupId>,
    unsaved: bool,
    unconverted: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Unsaved {
    #[error("the schedules saved by an earlier version of Mira couldn't be converted")]
    Unconverted,
    #[error("couldn't save the setups' ids: {0}")]
    Ids(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    setups: BTreeMap<SetupId, Schedule>,
}

#[derive(Serialize)]
struct File<'a> {
    setups: &'a BTreeMap<SetupId, Schedule>,
}

impl Store {
    fn open(path: PathBuf, accounts: &Path) -> Self {
        let mut store = Self {
            path,
            schedules: BTreeMap::new(),
            starting: HashSet::new(),
            unsaved: false,
            unconverted: false,
        };
        match fs::read(&store.path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(saved) => store.schedules = saved.setups,
                Err(error) => match serde_json::from_slice(&bytes) {
                    Ok(named) => store.unconverted = !store.adopt(named, accounts),
                    Err(_) => data_file::set_aside(&store.path, &error),
                },
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => data_file::set_aside(&store.path, &error),
        }
        store
    }

    fn adopt(&mut self, named: BTreeMap<String, Schedule>, accounts: &Path) -> bool {
        if named.is_empty() {
            return true;
        }
        let mut accounts = match Accounts::open(accounts.to_path_buf()) {
            Ok(accounts) => accounts,
            Err(error) => {
                tracing::error!(%error, "left the schedules as they were: couldn't read the saved setups");
                return false;
            }
        };
        let mut placed = BTreeMap::new();
        let mut unmatched = Vec::new();
        for (name, schedule) in named {
            match accounts.setup_named(&name) {
                Some(setup) => {
                    placed.insert(setup.id(), schedule);
                }
                None => unmatched.push(name),
            }
        }
        if !placed.is_empty()
            && let Err(error) = accounts.save_setup_ids()
        {
            tracing::error!(%error, "left the schedules as they were: couldn't save the setups' ids");
            return false;
        }
        if !unmatched.is_empty() {
            match data_file::copy_aside(&self.path) {
                Ok(backup) => {
                    tracing::warn!(?unmatched, backup = %backup.display(), "kept a copy of the schedules of setups that no longer exist");
                }
                Err(error) => {
                    tracing::error!(%error, ?unmatched, "left the schedules as they were: couldn't keep a copy of those whose setups no longer exist");
                    return false;
                }
            }
        }
        self.schedules = placed;
        self.save();
        true
    }

    fn save(&mut self) {
        if self.unconverted {
            return;
        }
        let file = File {
            setups: &self.schedules,
        };
        let saved = data_file::write_json(&self.path, &file);
        if let Err(error) = &saved {
            tracing::error!(%error, path = %self.path.display(), "couldn't save the schedules");
        }
        self.unsaved = saved.is_err();
    }

    fn forget(&mut self, setup: SetupId) -> bool {
        self.starting.remove(&setup);
        let forgotten = self.schedules.remove(&setup).is_some();
        if forgotten {
            self.save();
        }
        forgotten
    }

    fn awaits(&self, due: &Due) -> bool {
        self.starting.contains(&due.setup)
            && self
                .schedules
                .get(&due.setup)
                .is_some_and(|schedule| schedule.through == due.at)
    }

    fn record(&mut self, due: &Due, result: RunResult) {
        if !self.awaits(due) {
            return;
        }
        self.starting.remove(&due.setup);
        if let Some(schedule) = self.schedules.get_mut(&due.setup) {
            schedule.last = Some(Outcome { at: due.at, result });
            self.save();
        }
    }
}

pub(crate) struct Scheduler {
    store: Store,
    accounts: PathBuf,
    now: Box<dyn Fn() -> DateTime<Utc>>,
    wake: async_channel::Sender<()>,
}

impl Global for Scheduler {}

pub(crate) fn init(
    path: PathBuf,
    accounts: PathBuf,
    now: impl Fn() -> DateTime<Utc> + 'static,
    cx: &mut App,
) {
    let (wake, woken) = async_channel::bounded(1);
    cx.set_global(Scheduler {
        store: Store::open(path, &accounts),
        accounts,
        now: Box::new(now),
        wake,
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
pub(crate) struct Plan {
    pub(crate) enabled: bool,
    pub(crate) trigger: Trigger,
    pub(crate) grace_minutes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Planned {
    pub(crate) plan: Plan,
    pub(crate) last: Option<Outcome>,
    pub(crate) next: Option<DateTime<Utc>>,
}

pub(crate) fn planned(setup: SetupId, cx: &App) -> Option<Planned> {
    let scheduler = cx.global::<Scheduler>();
    let schedule = scheduler.store.schedules.get(&setup)?;
    let from = schedule.through.max((scheduler.now)());
    let next = schedule
        .enabled
        .then(|| match system_zone() {
            Some(zone) => schedule.trigger.after(from, &zone),
            None => schedule.trigger.after(from, &Local),
        })
        .flatten();
    Some(Planned {
        plan: Plan {
            enabled: schedule.enabled,
            trigger: schedule.trigger,
            grace_minutes: schedule.grace_minutes,
        },
        last: schedule.last,
        next,
    })
}

pub(crate) fn save(setup: SetupId, plan: Plan, cx: &mut App) -> Result<(), Unsaved> {
    let scheduler = cx.global_mut::<Scheduler>();
    if scheduler.store.unconverted {
        return Err(Unsaved::Unconverted);
    }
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
            enabled: plan.enabled,
            trigger: plan.trigger,
            grace_minutes: plan.grace_minutes,
            through,
            last,
        },
    );
    scheduler.store.save();
    let _ = scheduler.wake.try_send(());
    Ok(())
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

pub(crate) fn instant(wall: NaiveDateTime) -> DateTime<Utc> {
    match system_zone() {
        Some(zone) => schedule::instant(&zone, wall),
        None => schedule::instant(&Local, wall),
    }
}

pub(crate) fn reset_today(cx: &App) -> Option<DateTime<Utc>> {
    let midnight = instant(local(now(cx)).date().and_time(NaiveTime::MIN));
    let reset = Trigger::Reset { after_minutes: 0 };
    match system_zone() {
        Some(zone) => reset.after(midnight - TimeDelta::seconds(1), &zone),
        None => reset.after(midnight - TimeDelta::seconds(1), &Local),
    }
}

pub(crate) fn forget(setup: SetupId, cx: &mut App) {
    let scheduler = cx.global_mut::<Scheduler>();
    if scheduler.store.forget(setup) {
        let _ = scheduler.wake.try_send(());
    }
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
    for due in &step.due {
        scheduler.store.starting.insert(due.setup);
    }
    if step.changed || scheduler.store.unsaved {
        scheduler.store.save();
    }
    let accounts = scheduler.accounts.clone();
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
        if let Some(result) = start(&due, &accounts, cx).await {
            cx.update(|cx| cx.global_mut::<Scheduler>().store.record(&due, result));
        }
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
            readiness: Readiness::Checked,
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
    Unready(Unready),
    Conflicts(Vec<Account>),
    InputsUnreadable,
}

enum Step {
    Read(PathBuf),
    Started(Task<bool>),
}

#[derive(Clone, Copy)]
pub(crate) enum SavedSetup<'a> {
    Id(SetupId),
    Named(&'a str),
}

impl SavedSetup<'_> {
    fn of(self, accounts: &Accounts) -> Option<&Setup> {
        match self {
            SavedSetup::Id(id) => accounts.setup(id),
            SavedSetup::Named(name) => accounts.setup_named(name),
        }
    }
}

pub(crate) struct Request<'a> {
    pub(crate) setup: SavedSetup<'a>,
    pub(crate) start: SetupStart,
    pub(crate) conflicts: SetupConflicts,
    pub(crate) attention: Attention,
    pub(crate) script: Option<Chosen>,
    pub(crate) readiness: Readiness,
}

pub(crate) struct Chosen {
    pub(crate) script: PathBuf,
    pub(crate) keep: Box<dyn FnOnce(&mut App) -> bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readiness {
    Checked,
    Unchecked,
}

pub(crate) async fn start_as_saved(
    accounts: &Path,
    request: Request<'_>,
    wanted: impl Fn(&App) -> bool,
    cx: &mut AsyncApp,
) -> Result<Task<bool>, Unstarted> {
    let Request {
        setup,
        start,
        conflicts,
        attention,
        script: chosen,
        readiness,
    } = request;
    let (chosen, mut keep) = chosen.map(|chosen| (chosen.script, chosen.keep)).unzip();
    let mut read = None;
    loop {
        let step = cx.update(|cx| {
            if !wanted(cx) {
                return Err(Unstarted::Withdrawn);
            }
            let accounts = Accounts::open(accounts.to_path_buf()).map_err(|error| {
                tracing::error!(%error, "couldn't read the saved setups");
                Unstarted::Unreadable
            })?;
            let mut setup = setup.of(&accounts).ok_or(Unstarted::Gone)?.clone();
            if let Some(chosen) = &chosen {
                setup.script = Some(chosen.clone());
            }
            let script = setup.script.clone().ok_or(Unstarted::NoScript)?;
            if readiness == Readiness::Checked {
                let Some((_, inputs)) = read.as_ref().filter(|(of, _)| *of == script) else {
                    return Ok(Step::Read(script));
                };
                ruffle_view::ready_to_run(inputs, &script_inputs::saved(&script, cx))
                    .map_err(Unstarted::Unready)?;
            }
            let work =
                ruffle_view::prepare_saved_setup(&setup, accounts.list(), start, conflicts, cx)
                    .map_err(|unstartable| match unstartable {
                        Unstartable::NoScript => Unstarted::NoScript,
                        Unstartable::Conflicts(accounts) => Unstarted::Conflicts(accounts),
                        Unstartable::InputsUnreadable => Unstarted::InputsUnreadable,
                    })?;
            if keep.take().is_some_and(|keep| !keep(cx)) {
                return Err(Unstarted::Withdrawn);
            }
            Ok(Step::Started(ruffle_view::begin_saved_setup(
                work, attention, cx,
            )))
        })?;
        match step {
            Step::Read(script) => {
                let inputs = cx
                    .update(|cx| ruffle_view::read_inputs(script.clone(), cx))
                    .await;
                read = Some((script, inputs));
            }
            Step::Started(reached) => return Ok(reached),
        }
    }
}

#[cfg(test)]
mod tests;
