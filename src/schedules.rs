mod schedule;

use std::{
    collections::{BTreeMap, HashMap},
    future,
    path::PathBuf,
    ptr::NonNull,
    time::Duration,
};

use block2::RcBlock;
use chrono::{DateTime, Local, Utc};
use chrono_tz::Tz;
use gpui::{App, AppContext as _, AsyncApp, Global};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSSystemClockDidChangeNotification,
    NSSystemTimeZoneDidChangeNotification, NSTimeZone,
};

use self::schedule::{Due, Outcome, RunResult, Schedule};
use crate::{
    accounts::Accounts,
    data_file,
    ruffle_view::{self, SetupStart, Unready, Unstartable},
    script_inputs,
};

struct Store {
    path: PathBuf,
    schedules: BTreeMap<String, Schedule>,
    starting: HashMap<String, DateTime<Utc>>,
    unsaved: bool,
}

impl Store {
    fn open(path: PathBuf) -> Self {
        let schedules = data_file::load_json(&path);
        Self {
            path,
            schedules,
            starting: HashMap::new(),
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

    fn starting(&self, due: &Due) -> bool {
        self.starting.get(&due.setup) == Some(&due.at)
    }

    fn record(&mut self, due: &Due, result: RunResult) {
        if !self.starting(due) {
            return;
        }
        self.starting.remove(&due.setup);
        if let Some(schedule) = self.schedules.get_mut(&due.setup) {
            schedule.last = Some(Outcome { at: due.at, result });
            self.save();
        }
    }
}

struct Scheduler {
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
    let step = match system_zone() {
        Some(zone) => schedule::step(schedules, now, &zone),
        None => schedule::step(schedules, now, &Local),
    };
    for due in &step.due {
        scheduler.store.starting.insert(due.setup.clone(), due.at);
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
    NSTimeZone::resetSystemTimeZone();
    NSTimeZone::systemTimeZone().name().to_string().parse().ok()
}

fn fire(due: Due, accounts: PathBuf, cx: &mut App) {
    let accounts = cx.background_spawn(async move { Accounts::open(accounts) });
    cx.spawn(async move |cx| {
        let result = match start(&due, accounts.await, cx).await {
            Ok(()) => RunResult::Started,
            Err(result) => result,
        };
        cx.update(|cx| cx.global_mut::<Scheduler>().store.record(&due, result));
    })
    .detach();
}

async fn start(
    due: &Due,
    accounts: Result<Accounts, String>,
    cx: &mut AsyncApp,
) -> Result<(), RunResult> {
    let accounts = accounts.map_err(|error| {
        tracing::error!(%error, "couldn't read the saved setups");
        RunResult::AccountsUnreadable
    })?;
    let setup = accounts.setup(&due.setup).ok_or(RunResult::NoSetup)?;
    let script = setup.script.clone().ok_or(RunResult::NoScript)?;
    let read = cx
        .update(|cx| ruffle_view::read_inputs(script.clone(), cx))
        .await;
    let reached = cx.update(|cx| {
        if !cx.global::<Scheduler>().store.starting(due) {
            return Err(RunResult::NoSetup);
        }
        ruffle_view::ready_to_run(&read, &script_inputs::saved(&script, cx)).map_err(
            |unready| match unready {
                Unready::Broken => RunResult::ScriptBroken,
                Unready::Inputs => RunResult::NeedsInputs,
            },
        )?;
        ruffle_view::start_saved_setup(setup, accounts.list(), SetupStart::Fresh, Some(true), cx)
            .map_err(|unstartable| match unstartable {
                Unstartable::NoScript => RunResult::NoScript,
                Unstartable::InputsUnreadable => RunResult::InputsUnreadable,
                Unstartable::Conflicts(_) => {
                    unreachable!("a start that replaces conflicts never refuses over them")
                }
            })
    })?;
    reached.await.then_some(()).ok_or(RunResult::Unavailable)
}

#[cfg(test)]
mod tests;
