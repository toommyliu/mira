mod schedule;

use std::{
    collections::{BTreeMap, HashSet},
    future,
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

pub(crate) use self::schedule::{Days, Outcome, RunResult, Trigger};
use self::schedule::{Due, Schedule};
use crate::{
    accounts::Accounts,
    data_file,
    ruffle_view::{self, Attention, SetupStart, Unready, Unstartable},
    script_inputs,
};

struct Store {
    path: PathBuf,
    schedules: BTreeMap<String, Schedule>,
    starting: HashSet<String>,
    unsaved: bool,
}

impl Store {
    fn open(path: PathBuf) -> Self {
        let schedules = data_file::load_json(&path);
        Self {
            path,
            schedules,
            starting: HashSet::new(),
            unsaved: false,
        }
    }

    fn save(&mut self) {
        let saved = data_file::write_json(&self.path, &self.schedules);
        if let Err(error) = &saved {
            tracing::error!(%error, path = %self.path.display(), "couldn't save the schedules");
        }
        self.unsaved = saved.is_err();
    }

    fn rename(&mut self, old: &str, name: &str) {
        self.starting.remove(old);
        self.starting.remove(name);
        if let Some(schedule) = self.schedules.remove(old) {
            self.schedules.insert(name.to_owned(), schedule);
            self.save();
        }
    }

    fn forget(&mut self, setup: &str) -> bool {
        self.starting.remove(setup);
        let forgotten = self.schedules.remove(setup).is_some();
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
        store: Store::open(path),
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

pub(crate) fn planned(setup: &str, cx: &App) -> Option<Planned> {
    let scheduler = cx.global::<Scheduler>();
    let schedule = scheduler.store.schedules.get(setup)?;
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

pub(crate) fn save(setup: &str, plan: Plan, cx: &mut App) {
    let scheduler = cx.global_mut::<Scheduler>();
    let through = (scheduler.now)();
    let last = scheduler
        .store
        .schedules
        .get(setup)
        .and_then(|schedule| schedule.last);
    scheduler.store.schedules.insert(
        setup.to_owned(),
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

pub(crate) fn rename(old: &str, name: &str, cx: &mut App) {
    cx.global_mut::<Scheduler>().store.rename(old, name);
}

pub(crate) fn forget(setup: &str, cx: &mut App) {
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
        scheduler.store.starting.insert(due.setup.clone());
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

enum Step {
    Withdrawn,
    Read(PathBuf),
    Started(Task<bool>),
}

async fn start(due: &Due, accounts: &Path, cx: &mut AsyncApp) -> Option<RunResult> {
    let mut read = None;
    let reached = loop {
        let step = cx.update(|cx| {
            if !cx.global::<Scheduler>().store.awaits(due) {
                return Ok(Step::Withdrawn);
            }
            let accounts = Accounts::open(accounts.to_path_buf()).map_err(|error| {
                tracing::error!(%error, "couldn't read the saved setups");
                RunResult::AccountsUnreadable
            })?;
            let setup = accounts.setup(&due.setup).ok_or(RunResult::NoSetup)?;
            let script = setup.script.clone().ok_or(RunResult::NoScript)?;
            let Some((_, inputs)) = read.as_ref().filter(|(of, _)| *of == script) else {
                return Ok(Step::Read(script));
            };
            ruffle_view::ready_to_run(inputs, &script_inputs::saved(&script, cx)).map_err(
                |unready| match unready {
                    Unready::Broken => RunResult::ScriptBroken,
                    Unready::Inputs => RunResult::NeedsInputs,
                },
            )?;
            ruffle_view::start_saved_setup(
                setup,
                accounts.list(),
                SetupStart::Fresh,
                Some(true),
                Attention::Background,
                cx,
            )
            .map(Step::Started)
            .map_err(|unstartable| match unstartable {
                Unstartable::NoScript => RunResult::NoScript,
                Unstartable::InputsUnreadable => RunResult::InputsUnreadable,
                Unstartable::Conflicts(_) => {
                    unreachable!("a start that replaces conflicts never refuses over them")
                }
            })
        });
        match step {
            Ok(Step::Withdrawn) => return None,
            Ok(Step::Read(script)) => {
                let inputs = cx
                    .update(|cx| ruffle_view::read_inputs(script.clone(), cx))
                    .await;
                read = Some((script, inputs));
            }
            Ok(Step::Started(reached)) => break reached,
            Err(result) => return Some(result),
        }
    };
    Some(if reached.await {
        RunResult::Started
    } else {
        RunResult::Unavailable
    })
}

#[cfg(test)]
mod tests;
