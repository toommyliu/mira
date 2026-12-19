mod schedule;

use std::{
    collections::{BTreeMap, HashMap},
    fs, future, io,
    path::{Path, PathBuf},
    ptr::NonNull,
    rc::Rc,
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
    accounts::{
        Accounts,
        setups::{Assignment, Setup, SetupId},
    },
    data_file,
    ruffle_view::{self, InputError, Reached, SetupConflicts, SetupStart, Unstartable},
    script_inputs::{self, Values},
    scripting,
    tabs::launches::Attention,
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
        while let Some(_recovery) = cx.update(|cx| {
            cx.try_global::<script_inputs::ScriptInputStore>()?
                .open_error()?;
            Some(cx.observe_global::<script_inputs::ScriptInputStore>(|cx| {
                if cx
                    .global::<script_inputs::ScriptInputStore>()
                    .open_error()
                    .is_none()
                {
                    let _ = cx.global::<Scheduler>().wake.try_send(());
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
pub(crate) enum NextRun {
    At(DateTime<Utc>),
    Paused,
    Overdue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Planned {
    pub(crate) trigger: Trigger,
    pub(crate) last: Option<Outcome>,
    pub(crate) next: Option<NextRun>,
}

pub(crate) const RECOVERY_WARNING: &str = "Overdue runs may immediately replace active work.";

pub(crate) fn paused_by(cx: &App) -> Option<&script_inputs::Problem> {
    let problem = cx
        .try_global::<script_inputs::ScriptInputStore>()?
        .open_error()?;
    (!cx.try_global::<Scheduler>()?.store.schedules.is_empty()).then_some(problem)
}

pub(crate) fn planned(setup: SetupId, cx: &App) -> Option<Planned> {
    let scheduler = cx.global::<Scheduler>();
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
        Err(Unstarted::DotnetUnavailable(_)) => RunResult::DotnetUnavailable,
        Err(Unstarted::ScriptBroken(_)) => RunResult::ScriptBroken,
        Err(Unstarted::NeedsInputs(_)) => RunResult::NeedsInputs,
        Err(Unstarted::InputsUnreadable(_)) => RunResult::InputsUnreadable,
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
    ScriptBroken(Option<String>),
    DotnetUnavailable(scripting::RuntimeFailure),
    NeedsInputs(Option<String>),
    InputsUnreadable(Option<String>),
    Conflicts(ruffle_view::ConflictingJobs),
}

pub(crate) struct ResolvedInputs {
    pub(crate) values: Values,
    pub(crate) definition: Option<Rc<script_inputs::Definition>>,
}

pub(crate) type Resolved = HashMap<Assignment, ResolvedInputs>;

pub(crate) enum Check {
    Schedule,
    Start,
}

type Definition = Result<Option<Rc<script_inputs::Definition>>, InputError>;

#[derive(Default)]
pub(crate) struct Definitions(HashMap<PathBuf, Definition>);

impl Definitions {
    pub(crate) fn next(&self, setup: &Setup) -> Option<PathBuf> {
        setup
            .assignments()
            .map(|(_, assignment)| assignment.script)
            .find(|s| !self.0.contains_key(s))
    }

    pub(crate) fn insert(&mut self, script: PathBuf, read: ruffle_view::InputRead) {
        let definition = read
            .and_then(|read| read.inputs.map_err(InputError::invalid))
            .map(|inputs| inputs.map(Rc::new));
        self.0.insert(script, definition);
    }

    pub(crate) fn resolve(
        &self,
        setup: &Setup,
        check: Check,
        cx: &App,
    ) -> Result<Resolved, Unstarted> {
        let mut resolved = HashMap::new();
        let mut saved = HashMap::new();
        for (member, target) in setup.assignments() {
            if resolved.contains_key(&target) {
                continue;
            }
            let script = &target.script;
            let name = script.file_name().unwrap_or_default().to_string_lossy();
            let detail = |message: &str| {
                setup
                    .customized()
                    .then(|| format!("{member} · {name} — {message}"))
            };
            let definition = match self.0.get(script) {
                Some(Ok(definition)) => definition,
                Some(Err(InputError::DotnetUnavailable(message))) => {
                    return Err(Unstarted::DotnetUnavailable(message.clone()));
                }
                Some(Err(InputError::Script(..))) | None => {
                    return Err(Unstarted::ScriptBroken(detail(
                        "Check the script for errors in Scripts.",
                    )));
                }
            };
            let inputs = saved
                .entry(script.clone())
                .or_insert_with(|| script_inputs::for_launch(script, cx))
                .ok_or_else(|| {
                    Unstarted::InputsUnreadable(detail(
                        "Saved inputs couldn’t be read. Open Scripts to recover them.",
                    ))
                })?;
            let (label, values) = if let Some(id) = target.preset {
                let preset = inputs.preset(id).ok_or_else(|| {
                    Unstarted::NeedsInputs(detail("Preset missing. Choose another preset."))
                })?;
                (preset.name.as_str(), &preset.values)
            } else {
                ("Current inputs", &inputs.current)
            };
            let values = match definition {
                Some(definition) => definition.resolve(values).map_err(|problems| {
                    Unstarted::NeedsInputs(detail(&script_inputs::describe(label, &problems)))
                })?,
                None if matches!(check, Check::Schedule)
                    && crate::packages::is_skua_script(script) =>
                {
                    values.clone()
                }
                None if target.preset.is_some() => {
                    return Err(Unstarted::NeedsInputs(detail(&format!(
                        "“{label}” needs a script with inputs."
                    ))));
                }
                None => values.clone(),
            };
            resolved.insert(
                target,
                ResolvedInputs {
                    values,
                    definition: definition.clone(),
                },
            );
        }
        Ok(resolved)
    }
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
    fn id(self) -> SetupId {
        match self {
            Self::Id(id) | Self::Displayed { id, .. } => id,
        }
    }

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
    let mut definitions = Definitions::default();
    let mut opening = cx.update(|cx| ruffle_view::join_saved_setup(setup.id(), cx));
    loop {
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
            opening = ruffle_view::join_saved_setup(setup.id(), cx).or(opening.take());
            if let Some(chosen) = &chosen {
                setup.set_script(Some(chosen.clone()));
            }
            setup.script.as_ref().ok_or(Unstarted::NoScript)?;
            if let Some(script) = definitions.next(&setup) {
                return Ok(Step::Read(script));
            }
            let inputs = definitions.resolve(&setup, Check::Start, cx)?;
            let work =
                ruffle_view::prepare_with_inputs(&setup, &accounts, start, &conflicts, inputs, cx)
                    .map_err(|unstartable| match unstartable {
                        Unstartable::NoScript => Unstarted::NoScript,
                        Unstartable::PlayersFailed => Unstarted::PlayersFailed,
                        Unstartable::Conflicts(accounts) => Unstarted::Conflicts(accounts),
                        Unstartable::InputsUnreadable => Unstarted::InputsUnreadable(None),
                        Unstartable::DuplicateMember => Unstarted::Unreadable,
                    })?;
            if keep.take().is_some_and(|keep| !keep(&accounts, cx)) {
                return Err(Unstarted::Withdrawn);
            }
            if let Some(opening) = opening.take().filter(|opening| opening.matches(&work, cx)) {
                return Ok(Step::Started(opening.join(attention, cx)));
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
                definitions.insert(script, inputs);
            }
            Step::Started(reached) => return Ok(reached),
        }
    }
}

#[cfg(test)]
mod tests;
