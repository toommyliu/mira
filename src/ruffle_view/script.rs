use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};

use super::{
    RuffleView, ScriptPhase, ScriptState,
    inputs_dialog::{InputsDialog, InputsEvent, Preflight, Purpose, preflight},
    inputs_form::{self, Read},
    queue::{self, Queue},
    script_dialog::ScriptDialogs,
    script_log::Event,
    script_names,
};
use crate::{
    accounts::AccountId,
    automation::watchdog::{Action, Fired},
    packages,
    ruffle::{Command, Msg},
    script_inputs,
    scripting::{Declared, Launch, Level, Limit, Limits, Outcome, Run, Supplied},
};

pub(super) struct Finished(pub(super) PathBuf);

impl EventEmitter<Finished> for RuffleView {}

#[derive(Default)]
pub(super) struct Script {
    loaded: Option<Loaded>,
    dialogs: Option<Dialogs>,
    leaving: Option<Task<()>>,
    restart: Option<Restart>,
    next: Option<Next>,
    inputs: Option<Inputs>,
    checking: Option<(Purpose, Task<()>)>,
    declares: Option<(PathBuf, bool)>,
    reads: u64,
}

struct Inputs {
    view: Entity<InputsDialog>,
    _events: Subscription,
}

struct Next {
    launch: Launch,
    start: bool,
}

struct Restart {
    account: Option<AccountId>,
    queued: bool,
    resume: Resume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resume {
    Reconnected,
    Now,
    Relog,
    Relogging,
}

impl Resume {
    fn ready(self) -> bool {
        matches!(self, Resume::Reconnected | Resume::Now)
    }
}

struct Loaded {
    launch: Launch,
    character: Option<AccountId>,
    phase: Phase,
    since: Instant,
}

struct Dialogs {
    view: Entity<ScriptDialogs>,
    waiting: bool,
    _changes: Subscription,
}

enum Phase {
    Ready,
    Preparing { _moving: Task<()> },
    Running { run: Run, stopping: bool },
    Interrupted,
    Finished(Outcome),
}

impl Script {
    pub(super) fn running(&self) -> bool {
        matches!(
            self.loaded,
            Some(Loaded {
                phase: Phase::Preparing { .. } | Phase::Running { .. },
                ..
            })
        )
    }

    fn live(&self) -> bool {
        matches!(
            self.loaded,
            Some(Loaded {
                phase: Phase::Running {
                    stopping: false,
                    ..
                },
                ..
            })
        )
    }

    pub(super) fn watched(&self) -> Option<Instant> {
        let waiting = self.dialogs.as_ref().is_some_and(|dialogs| dialogs.waiting);
        self.loaded
            .as_ref()
            .filter(|_| self.live() && !waiting)
            .map(|loaded| loaded.since)
    }

    pub(super) fn restarting(&self) -> bool {
        self.restart.is_some()
    }

    fn plan_restart(&mut self, account: Option<AccountId>, resume: Resume) {
        self.restart = Some(Restart {
            account,
            queued: false,
            resume,
        });
    }

    fn watchdog_restart(
        &mut self,
        run: Instant,
        account: Option<AccountId>,
        action: Action,
    ) -> bool {
        if self.watched() != Some(run) {
            return false;
        }
        let resume = match action {
            Action::Restart => Resume::Now,
            Action::Relogin => Resume::Relog,
        };
        self.plan_restart(account, resume);
        true
    }

    fn hold_restart(&mut self, mut restart: Restart, queued: bool) -> bool {
        restart.queued = queued;
        let relog = restart.resume == Resume::Relog;
        if relog {
            restart.resume = Resume::Relogging;
        }
        self.restart = Some(restart);
        relog
    }

    fn ready_restart(&mut self) -> Option<Restart> {
        self.restart.take_if(|restart| restart.resume.ready())
    }

    fn ran_as(&self, character: Option<&AccountId>) -> bool {
        let bound = self
            .loaded
            .as_ref()
            .and_then(|loaded| loaded.character.as_ref());
        bound.is_none() || bound == character
    }

    pub(super) fn went_offline(&mut self) {
        if let Some(restart) = &mut self.restart
            && restart.resume == Resume::Relogging
        {
            restart.resume = Resume::Now;
        }
    }

    pub(super) fn stoppable(&self) -> bool {
        self.running()
            || matches!(
                self.loaded,
                Some(Loaded {
                    phase: Phase::Interrupted,
                    ..
                })
            )
    }

    pub(super) fn can_stop(&self) -> bool {
        let stopping = matches!(
            self.loaded,
            Some(Loaded {
                phase: Phase::Running { stopping: true, .. },
                ..
            })
        );
        (self.stoppable() && !stopping)
            || self.next.as_ref().is_some_and(|next| next.start)
            || matches!(self.checking, Some((Purpose::Start, _)))
    }

    fn bind(&mut self, character: &AccountId) -> bool {
        let running = self.running();
        match &mut self.loaded {
            Some(loaded) if running => {
                loaded.character.get_or_insert_with(|| character.clone()) == character
            }
            _ => true,
        }
    }

    fn load(&mut self, launch: Launch, start: bool) {
        self.next = Some(Next { launch, start });
    }

    fn hold_next(&mut self) {
        if let Some(next) = &mut self.next {
            next.start = false;
        }
    }

    fn end(&mut self, outcome: Outcome, interrupted: bool) {
        if let Some(loaded) = &mut self.loaded {
            loaded.since = Instant::now();
            loaded.phase = if interrupted {
                Phase::Interrupted
            } else {
                Phase::Finished(outcome)
            };
        }
    }

    fn take_next(&mut self) -> bool {
        if self.stoppable() {
            return false;
        }
        let Some(Next { launch, start }) = self.next.take() else {
            return false;
        };
        self.loaded = Some(Loaded {
            launch,
            character: None,
            phase: Phase::Ready,
            since: Instant::now(),
        });
        start
    }

    pub(super) fn entry(&self) -> Option<&PathBuf> {
        self.loaded.as_ref().map(|loaded| &loaded.launch.entry)
    }

    fn upcoming(&self) -> Option<&PathBuf> {
        self.next
            .as_ref()
            .map(|next| &next.launch.entry)
            .or_else(|| self.entry())
    }

    pub(super) fn has_inputs(&self) -> bool {
        let Some(entry) = self.upcoming() else {
            return false;
        };
        match &self.declares {
            Some((read, declares)) if read == entry => *declares,
            _ => true,
        }
    }

    fn next_read(&mut self) -> u64 {
        self.reads += 1;
        self.reads
    }

    fn read(&mut self, entry: &Path, read: &Read, issued: u64) -> bool {
        if issued != self.reads {
            return false;
        }
        let declares = declares_inputs(read);
        let before = self.has_inputs();
        self.declares = Some((entry.to_path_buf(), declares));
        self.has_inputs() != before
    }

    pub(super) fn inputs(&self) -> Option<Entity<InputsDialog>> {
        Some(self.inputs.as_ref()?.view.clone())
    }

    pub(super) fn asking_inputs(&self, cx: &App) -> bool {
        self.inputs
            .as_ref()
            .is_some_and(|inputs| inputs.view.read(cx).open())
    }

    fn start_launch(&self, cx: &App) -> Option<Launch> {
        let entry = self.entry()?.clone();
        let inputs = script_inputs::saved(&entry, cx);
        Some(Launch { entry, inputs })
    }

    fn rerun(&self) -> Option<Launch> {
        Some(self.loaded.as_ref()?.launch.clone())
    }

    pub(super) fn failure(&self) -> Option<String> {
        match &self.loaded.as_ref()?.phase {
            Phase::Finished(outcome) => failure(outcome),
            Phase::Ready | Phase::Preparing { .. } | Phase::Running { .. } | Phase::Interrupted => {
                None
            }
        }
    }

    pub(super) fn dialogs(&self) -> Option<Entity<ScriptDialogs>> {
        Some(self.dialogs.as_ref()?.view.clone())
    }

    pub(super) fn state(&self, cx: &App) -> Option<ScriptState> {
        let Loaded {
            launch,
            phase,
            since,
            ..
        } = self.loaded.as_ref()?;
        let waiting = self.dialogs.as_ref().is_some_and(|dialogs| dialogs.waiting);
        let phase = match phase {
            Phase::Ready => return None,
            Phase::Preparing { .. } => ScriptPhase::Running,
            Phase::Interrupted => ScriptPhase::Queued,
            Phase::Running {
                stopping: false, ..
            } if waiting => ScriptPhase::NeedsInput,
            Phase::Running {
                stopping: false, ..
            } => ScriptPhase::Running,
            Phase::Running { stopping: true, .. } => ScriptPhase::Stopping,
            Phase::Finished(_) if self.leaving.is_some() => ScriptPhase::Stopping,
            Phase::Finished(Outcome::Completed | Outcome::Exited { .. }) => ScriptPhase::Finished,
            Phase::Finished(Outcome::Stopped) => ScriptPhase::Stopped,
            Phase::Finished(_) => ScriptPhase::Failed(self.failure().unwrap_or_default().into()),
        };
        Some(ScriptState {
            entry: launch.entry.clone(),
            name: script_names::name(&launch.entry, cx),
            phase,
            since: Some(*since),
        })
    }

    pub(super) fn status(&self, cx: &App) -> Option<String> {
        let Loaded { launch, phase, .. } = self.loaded.as_ref()?;
        let name = script_names::name(&launch.entry, cx);
        let waiting = self.dialogs.as_ref().is_some_and(|dialogs| dialogs.waiting);
        match phase {
            Phase::Ready => None,
            Phase::Preparing { .. } => Some(format!("Starting {name}")),
            Phase::Interrupted => Some(format!("{name} restarts after reconnecting")),
            Phase::Running {
                stopping: false, ..
            } if waiting => Some(format!("{name} is waiting for you")),
            Phase::Running {
                stopping: false, ..
            } => Some(format!("Running {name}")),
            Phase::Running { stopping: true, .. } => Some(format!("Stopping {name}")),
            Phase::Finished(_) if self.leaving.is_some() => Some(format!("Stopping {name}")),
            Phase::Finished(outcome) => Some(match outcome {
                Outcome::Completed => format!("{name} finished"),
                Outcome::Failed { message, .. } => format!("{name} failed: {message}"),
                Outcome::Stopped => format!("{name} stopped"),
                Outcome::Exited { .. } => format!("{name} exited"),
                Outcome::Killed(Limit::Turn) => {
                    format!("{name} was stopped for running too long without waiting")
                }
                Outcome::Killed(Limit::Memory) => {
                    format!("{name} was stopped for using too much memory")
                }
            }),
        }
    }
}

fn declares_inputs(read: &Read) -> bool {
    !matches!(
        read,
        Ok(Declared {
            inputs: Ok(None),
            ..
        })
    )
}

pub(super) fn failure(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Failed { message, .. } => Some(message.clone()),
        Outcome::Killed(Limit::Turn) => Some("Stopped for running too long without waiting".into()),
        Outcome::Killed(Limit::Memory) => Some("Stopped for using too much memory".into()),
        Outcome::Completed | Outcome::Stopped | Outcome::Exited { .. } => None,
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Unready {
    Broken,
    Inputs,
}

pub(crate) fn ready_to_run(read: &Read, saved: &Supplied) -> Result<(), Unready> {
    match read {
        Err(_) | Ok(Declared { inputs: Err(_), .. }) => Err(Unready::Broken),
        Ok(_) if preflight(read, saved) == Preflight::Ask => Err(Unready::Inputs),
        Ok(_) => Ok(()),
    }
}

impl RuffleView {
    pub(crate) fn load_script(&mut self, entry: PathBuf, start: bool, cx: &mut Context<Self>) {
        let inputs = script_inputs::saved(&entry, cx);
        self.stop_script(cx);
        self.script.load(
            Launch {
                entry: entry.clone(),
                inputs,
            },
            start,
        );
        if self.script.take_next() {
            self.request_start(cx);
        } else {
            self.check_inputs(entry, Purpose::Fill, cx);
        }
        self.changed(cx);
    }

    pub(super) fn edit_inputs(&mut self, cx: &mut Context<Self>) {
        if self.script.asking_inputs(cx) {
            return;
        }
        if let Some(entry) = self.script.upcoming().cloned() {
            self.check_inputs(entry, Purpose::Edit, cx);
        }
    }

    pub(super) fn request_start(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.script.entry().filter(|_| !self.script.running()) {
            self.check_inputs(entry.clone(), Purpose::Start, cx);
        }
    }

    fn check_inputs(&mut self, entry: PathBuf, purpose: Purpose, cx: &mut Context<Self>) {
        let issued = self.script.next_read();
        let read = inputs_form::read(entry.clone(), cx);
        let checking = cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.script.checking = None;
                if this.script.upcoming() != Some(&entry) {
                    return;
                }
                if this.script.read(&entry, &read, issued) {
                    this.changed(cx);
                }
                let saved = script_inputs::saved(&entry, cx);
                let ask = (purpose == Purpose::Edit && declares_inputs(&read))
                    || preflight(&read, &saved) == Preflight::Ask;
                match purpose {
                    Purpose::Start if this.script.running() => {}
                    Purpose::Start if !ask => this.start_loaded_script(cx),
                    _ if ask => this.ask_inputs(entry, read, purpose, cx),
                    _ => {}
                }
            });
        });
        self.script.checking = Some((purpose, checking));
    }

    fn ask_inputs(&mut self, entry: PathBuf, read: Read, purpose: Purpose, cx: &mut Context<Self>) {
        if let Some(inputs) = &self.script.inputs {
            let view = inputs.view.clone();
            let shown = view.read_with(cx, |view, _| view.open() && *view.script() == entry);
            if shown {
                if purpose == Purpose::Start {
                    view.update(cx, |view, cx| view.ask_to_start(cx));
                }
                return;
            }
        }
        let running = self.script.running();
        let view = cx.new(|cx| InputsDialog::new(entry, read, purpose, running, cx));
        let events = cx.subscribe(&view, |this, view, event: &InputsEvent, cx| match event {
            InputsEvent::Start(values) => {
                let entry = view.read(cx).script().clone();
                if this.script.entry() == Some(&entry) {
                    let inputs = Supplied::Values(values.clone());
                    this.start_script(Launch { entry, inputs }, cx);
                }
            }
            InputsEvent::Closed => this.changed(cx),
        });
        self.script.inputs = Some(Inputs {
            view,
            _events: events,
        });
        self.changed(cx);
    }

    fn probe_inputs(&mut self, entry: PathBuf, cx: &mut Context<Self>) {
        let issued = self.script.next_read();
        let read = inputs_form::read(entry.clone(), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.script.upcoming() == Some(&entry) && this.script.read(&entry, &read, issued)
                {
                    this.changed(cx);
                }
            });
        })
        .detach();
    }

    fn start_loaded_script(&mut self, cx: &mut Context<Self>) {
        if let Some(launch) = self.script.start_launch(cx) {
            self.start_script(launch, cx);
        }
    }

    pub(super) fn restart_script(&mut self, cx: &mut Context<Self>) {
        if let Some(launch) = self.script.rerun() {
            self.start_script(launch, cx);
        }
    }

    pub(super) fn start_script(&mut self, launch: Launch, cx: &mut Context<Self>) {
        self.begin_script(launch, true, cx);
    }

    pub(super) fn begin_script(&mut self, launch: Launch, fresh: bool, cx: &mut Context<Self>) {
        if self.script.running() {
            return;
        }
        self.probe_inputs(launch.entry.clone(), cx);
        self.script.leaving = None;
        self.script.restart = None;
        let entries = self.queue.entries();
        let place = entries
            .iter()
            .position(queue::Entry::running)
            .map(|at| (at + 1, entries.len()));
        self.log_run(&launch.entry, Event::Started { place }, cx);
        let character = self.character().map(AccountId::of);
        if !fresh || !self.automation.scripts().safe_start_stop {
            return self.run_script(launch, character, cx);
        }
        let ready = launch.clone();
        let moving = self.retreat(cx, move |this, cx| {
            let character = this
                .script
                .loaded
                .as_mut()
                .and_then(|loaded| loaded.character.take());
            this.run_script(ready, character, cx)
        });
        self.script.loaded = Some(Loaded {
            launch,
            character,
            phase: Phase::Preparing { _moving: moving },
            since: Instant::now(),
        });
        self.changed(cx);
    }

    fn retreat(
        &self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let (moved, arrived) = async_channel::bounded(1);
        self.session.command(Command::Retreat(moved));
        let span = self.span.clone();
        cx.spawn(async move |this, cx| {
            let failed = match arrived.recv().await {
                Ok(Err(error)) => {
                    span.in_scope(|| tracing::warn!(%error, "couldn't move somewhere safe"));
                    Some(error.to_string())
                }
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if let (Some(error), Some(entry)) = (&failed, this.script.entry()) {
                    this.log_run(entry, Event::RetreatFailed(error.clone()), cx);
                }
                then(this, cx)
            });
        })
    }

    fn log_run(&self, entry: &Path, event: Event, cx: &mut Context<Self>) {
        let script = script_names::name(entry, cx);
        self.script_log
            .update(cx, |log, cx| log.run(script, event, cx));
    }

    fn run_script(&mut self, launch: Launch, character: Option<AccountId>, cx: &mut Context<Self>) {
        script_names::refresh(&launch.entry, cx);
        let inbox = self.session.inbox();
        let path = launch.entry.clone();
        let (finished, outcome) = async_channel::bounded(1);
        let (asks, asked) = async_channel::unbounded();
        let installed = packages::packages(cx).read(cx).root().to_owned();
        let sink = self.script_log.read(cx).sink();
        let started = self.span.in_scope(|| {
            Run::start(
                launch.clone(),
                installed,
                Limits::default(),
                Box::new(move |level, message| {
                    match level {
                        Level::Debug => tracing::debug!(target: "mira::script", "{message}"),
                        Level::Info => tracing::info!(target: "mira::script", "{message}"),
                        Level::Warn => tracing::warn!(target: "mira::script", "{message}"),
                        Level::Error => tracing::error!(target: "mira::script", "{message}"),
                    }
                    sink.push(level, message);
                }),
                Box::new(move |message| inbox.post(Msg::Script(message))),
                Box::new(move |message| {
                    let _ = asks.try_send(message);
                }),
                move |outcome| {
                    if let Outcome::Failed { message, stack } = &outcome {
                        tracing::warn!(
                            target: "mira::script",
                            path = %path.display(),
                            error = %message,
                            stack = stack.as_deref(),
                            "script failed"
                        );
                    }
                    let _ = finished.try_send(outcome);
                },
            )
        });
        let phase = match started {
            Ok(run) => {
                let dialogs = self.script_dialogs(cx);
                dialogs.update(cx, |dialogs, cx| {
                    dialogs.start(launch.entry.clone(), asked, cx)
                });
                cx.spawn(async move |this, cx| {
                    let outcome = outcome.recv().await.unwrap_or_else(|_| Outcome::Failed {
                        message: "The script stopped without reporting how it ended.".into(),
                        stack: None,
                    });
                    let _ = this.update(cx, |this, cx| this.script_ended(outcome, cx));
                })
                .detach();
                Phase::Running {
                    run,
                    stopping: false,
                }
            }
            Err(error) => {
                self.span.in_scope(|| {
                    tracing::warn!(
                        target: "mira::script",
                        path = %launch.entry.display(),
                        %error,
                        "couldn't start the script"
                    )
                });
                let outcome = Outcome::Failed {
                    message: error.to_string(),
                    stack: None,
                };
                self.script.loaded = Some(Loaded {
                    launch,
                    character,
                    phase: Phase::Finished(outcome.clone()),
                    since: Instant::now(),
                });
                self.script_ended(outcome, cx);
                return;
            }
        };
        self.script.loaded = Some(Loaded {
            launch,
            character,
            phase,
            since: Instant::now(),
        });
        self.changed(cx);
    }

    fn script_dialogs(&mut self, cx: &mut Context<Self>) -> Entity<ScriptDialogs> {
        if let Some(dialogs) = &self.script.dialogs {
            return dialogs.view.clone();
        }
        let this = cx.weak_entity();
        let stop = move |cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.stop_script(cx));
        };
        let view = cx.new(|cx| ScriptDialogs::new(stop, cx));
        let changes = cx.observe(&view, |this, view, cx| {
            let waiting = view.read(cx).waiting();
            if let Some(dialogs) = &mut this.script.dialogs
                && dialogs.waiting != waiting
            {
                dialogs.waiting = waiting;
                this.changed(cx);
            }
        });
        self.script.dialogs = Some(Dialogs {
            view: view.clone(),
            waiting: false,
            _changes: changes,
        });
        view
    }

    fn script_ended(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        let close_tab = matches!(
            outcome,
            Outcome::Exited {
                close_tab: true,
                ..
            }
        );
        let ran = matches!(
            self.script.loaded,
            Some(Loaded {
                phase: Phase::Running { .. },
                ..
            })
        );
        let logout = matches!(outcome, Outcome::Exited { logout: true, .. });
        let restart = self.script.restart.take().filter(|_| !logout);
        let interrupted = restart.is_some();
        if let Some(loaded) = &self.script.loaded {
            let event = match restart.as_ref().map(|restart| restart.resume) {
                None => Some(Event::Ended {
                    outcome: outcome.clone(),
                    took: loaded.since.elapsed(),
                }),
                Some(Resume::Reconnected) => Some(Event::Interrupted),
                Some(Resume::Now | Resume::Relog | Resume::Relogging) => None,
            };
            if let Some(event) = event {
                self.log_run(&loaded.launch.entry, event, cx);
            }
        }
        if let Some(restart) = restart {
            let queued = self.queue.running().is_some();
            if self.script.hold_restart(restart, queued) {
                self.session.relog();
            }
        } else {
            self.queue.ended(&outcome, Instant::now());
        }
        let finished =
            !interrupted && matches!(outcome, Outcome::Completed | Outcome::Exited { .. });
        if finished && let Some(entry) = self.script.entry() {
            cx.emit(Finished(entry.clone()));
        }
        self.script.end(outcome, interrupted);
        let start = self.script.take_next();
        if let Some(dialogs) = &self.script.dialogs {
            dialogs.view.update(cx, |dialogs, cx| dialogs.end(cx));
        }
        if close_tab {
            cx.emit(super::TabRequest::Close);
        } else {
            self.resume_script(cx);
            self.run_next(ran, cx);
            if start {
                self.request_start(cx);
            } else if ran
                && !logout
                && self.online()
                && !self.script.running()
                && !self.script.restarting()
                && self.automation.scripts().safe_start_stop
            {
                self.script.leaving = Some(self.retreat(cx, |this, cx| {
                    this.script.leaving = None;
                    this.changed(cx);
                }));
            }
        }
        self.changed(cx);
    }

    pub(crate) fn queued(&self) -> (usize, bool) {
        (self.queue.ahead(), self.queue.playing())
    }

    pub(super) fn edit_queue(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue)) {
        edit(&mut self.queue);
        self.run_queued(cx);
        self.changed(cx);
    }

    pub(crate) fn stop_script(&mut self, cx: &mut Context<Self>) {
        self.script.checking = None;
        self.script.hold_next();
        self.queue.pause();
        self.skip_script(cx);
        self.changed(cx);
    }

    pub(super) fn skip_script(&mut self, cx: &mut Context<Self>) {
        let restart = self.script.restart.take();
        if let Some(Loaded {
            phase: Phase::Interrupted,
            ..
        }) = &self.script.loaded
        {
            self.script.end(Outcome::Stopped, false);
            if let Some(entry) = self.script.entry() {
                let ended = Event::Ended {
                    outcome: Outcome::Stopped,
                    took: Duration::ZERO,
                };
                self.log_run(entry, ended, cx);
            }
            if restart.is_some_and(|restart| restart.queued) {
                self.queue.ended(&Outcome::Stopped, Instant::now());
            }
            self.run_queued(cx);
            self.changed(cx);
            return;
        }
        self.end_run(cx);
    }

    fn end_run(&mut self, cx: &mut Context<Self>) {
        match &mut self.script.loaded {
            Some(Loaded {
                phase: Phase::Running { run, stopping },
                ..
            }) => {
                run.stop();
                *stopping = true;
                self.changed(cx);
            }
            Some(Loaded {
                phase: Phase::Preparing { .. },
                ..
            }) => self.script_ended(Outcome::Stopped, cx),
            _ => {}
        }
    }

    pub(super) fn connection_lost(&mut self, cx: &mut Context<Self>) {
        let running = matches!(
            self.script.loaded,
            Some(Loaded {
                phase: Phase::Preparing { .. }
                    | Phase::Running {
                        stopping: false,
                        ..
                    },
                ..
            })
        );
        let restarts = self.automation.scripts().restart_after_reconnect;
        let Some(account) = self.linked_account().filter(|_| running && restarts) else {
            return;
        };
        self.script.plan_restart(Some(account), Resume::Reconnected);
        self.end_run(cx);
    }

    pub(super) fn watchdog_fired(&mut self, fired: Fired, cx: &mut Context<Self>) {
        let action = match fired.action {
            Action::Relogin if !self.login_captured => Action::Restart,
            action => action,
        };
        if !self.online()
            || !self
                .script
                .watchdog_restart(fired.run, self.linked_account(), action)
        {
            return;
        }
        if let Some(entry) = self.script.entry() {
            self.log_run(entry, Event::Watchdog { fired, action }, cx);
        }
        self.end_run(cx);
    }

    pub(super) fn bind_script(&mut self, player: &str, cx: &mut Context<Self>) {
        if self.script.bind(&AccountId::of(player)) {
            return;
        }
        if let Some(entry) = self.script.entry() {
            self.span.in_scope(|| {
                tracing::warn!(
                    target: "mira::script",
                    path = %entry.display(),
                    character = player,
                    "stopped the script because a different character signed in"
                )
            });
            self.log_run(entry, Event::CharacterChanged, cx);
        }
        if let Some(Loaded {
            phase: Phase::Running { run, .. },
            ..
        }) = &self.script.loaded
        {
            run.refuse_game_calls();
        }
        self.stop_script(cx);
    }

    pub(super) fn resume_script(&mut self, cx: &mut Context<Self>) {
        if !self.online() || self.script.running() {
            return;
        }
        let Some(restart) = self.script.ready_restart() else {
            return;
        };
        let account = self.linked_account();
        let character = self.character().map(AccountId::of);
        let same = account == restart.account
            && (account.is_some() || self.script.ran_as(character.as_ref()));
        let Some(loaded) = &mut self.script.loaded else {
            return;
        };
        let launch = loaded.launch.clone();
        loaded.phase = Phase::Finished(Outcome::Stopped);
        loaded.since = Instant::now();
        if !same {
            self.log_run(&launch.entry, Event::NotRestarted, cx);
            if restart.queued {
                self.queue.ended(&Outcome::Stopped, Instant::now());
                self.queue.pause();
            }
        } else if restart.queued {
            self.queue.requeue();
            self.run_queued(cx);
        } else {
            self.start_script(launch, cx);
        }
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::scripting::{self, Supplied};

    #[test]
    fn a_script_with_an_error_or_unset_inputs_is_not_ready_to_run() {
        let read = |source: &str| -> Read {
            scripting::extract("hunt.ts", Path::new("hunt.ts"), source)
                .map_err(|error| ("This script has an error", error.into_message()))
        };
        let saved = |kills: Option<u64>| {
            let values = kills
                .map(|kills| json!({ "kills": kills }))
                .unwrap_or(json!({}));
            Supplied::Values(values.as_object().unwrap().clone())
        };
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

        assert_eq!(
            ready_to_run(
                &Err(("This script can't be read", String::new())),
                &saved(None)
            ),
            Err(Unready::Broken)
        );
        assert_eq!(
            ready_to_run(&read("Army.\nexport default function* () {}"), &saved(None)),
            Err(Unready::Broken)
        );
        assert_eq!(
            ready_to_run(&read("export const inputs = { kills: {} };"), &saved(None)),
            Err(Unready::Broken)
        );
        assert_eq!(
            ready_to_run(&read(kills), &saved(None)),
            Err(Unready::Inputs)
        );
        assert_eq!(
            ready_to_run(&read(kills), &Supplied::StoreUnreadable),
            Err(Unready::Inputs)
        );
        assert_eq!(ready_to_run(&read(kills), &saved(Some(5))), Ok(()));
        assert_eq!(
            ready_to_run(&read("export default function* () {}"), &saved(None)),
            Ok(())
        );
    }

    fn preparing(character: Option<&str>) -> Script {
        Script {
            loaded: Some(Loaded {
                launch: Launch {
                    entry: PathBuf::from("hunt.ts"),
                    inputs: Supplied::Values(Default::default()),
                },
                character: character.map(AccountId::of),
                phase: Phase::Preparing {
                    _moving: Task::ready(()),
                },
                since: Instant::now(),
            }),
            ..Script::default()
        }
    }

    fn running(character: &str, stopping: bool) -> Script {
        let launch = Launch {
            entry: PathBuf::from("missing-hunt.ts"),
            inputs: Supplied::Values(Default::default()),
        };
        let run = Run::start(
            launch.clone(),
            std::env::temp_dir(),
            Limits::default(),
            Box::new(|_, _| {}),
            Box::new(|_| {}),
            Box::new(|_| {}),
            |_| {},
        )
        .unwrap();
        Script {
            loaded: Some(Loaded {
                launch,
                character: Some(AccountId::of(character)),
                phase: Phase::Running { run, stopping },
                since: Instant::now(),
            }),
            ..Script::default()
        }
    }

    fn end_with_restart(script: &mut Script, queued: bool) -> bool {
        let restart = script.restart.take().expect("a restart was planned");
        script.end(Outcome::Stopped, true);
        script.hold_restart(restart, queued)
    }

    fn live_run(script: &Script) -> Instant {
        script.watched().expect("a live run")
    }

    #[test]
    fn a_watchdog_fire_for_an_earlier_run_is_ignored() {
        let mut script = running("main", false);
        let earlier = live_run(&script) - Duration::from_secs(1);
        assert!(!script.watchdog_restart(earlier, Some(AccountId::of("main")), Action::Restart));
        assert!(!script.restarting());
    }

    #[test]
    fn a_watchdog_restart_resumes_as_soon_as_the_run_ends() {
        let main = AccountId::of("main");
        let mut script = running("main", false);
        assert!(script.watchdog_restart(live_run(&script), Some(main.clone()), Action::Restart));
        assert!(!end_with_restart(&mut script, false), "no relog");
        let restart = script.ready_restart().expect("ready to start again");
        assert_eq!(restart.account, Some(main));
        assert!(!script.restarting());
    }

    #[test]
    fn a_watchdog_relog_resumes_only_after_the_tab_has_gone_offline() {
        let main = AccountId::of("main");
        let mut script = running("main", false);
        assert!(script.watchdog_restart(live_run(&script), Some(main.clone()), Action::Relogin));
        assert!(
            end_with_restart(&mut script, true),
            "asks the player to relog"
        );
        assert!(
            script.ready_restart().is_none(),
            "the old connection is still up"
        );
        assert!(script.restarting());
        script.went_offline();
        let restart = script.ready_restart().expect("ready once back online");
        assert_eq!(restart.account, Some(main));
        assert!(restart.queued);
    }

    #[test]
    fn a_lost_connection_restart_does_not_wait_for_a_relog() {
        let mut script = running("main", false);
        script.plan_restart(Some(AccountId::of("main")), Resume::Reconnected);
        assert!(!end_with_restart(&mut script, false));
        assert!(script.ready_restart().is_some());
    }

    #[test]
    fn a_watchdog_fire_without_a_live_run_is_ignored() {
        let main = || Some(AccountId::of("main"));
        for mut script in [
            Script::default(),
            preparing(Some("main")),
            running("main", true),
        ] {
            assert!(!script.watchdog_restart(Instant::now(), main(), Action::Restart));
            assert!(!script.restarting());
        }
    }

    #[test]
    fn a_tab_without_a_saved_account_restarts_only_for_the_character_that_ran() {
        let (main, alt) = (AccountId::of("main"), AccountId::of("alt"));
        let mut script = running("main", false);
        assert!(script.watchdog_restart(live_run(&script), None, Action::Relogin));
        assert!(end_with_restart(&mut script, false));
        script.went_offline();
        assert!(
            script.bind(&alt),
            "an interrupted script holds no character"
        );
        assert!(script.ran_as(Some(&main)));
        assert!(!script.ran_as(Some(&alt)));
        assert!(!script.ran_as(None));
    }

    #[test]
    fn a_watchdog_restart_works_on_a_tab_without_a_saved_account() {
        let mut script = running("main", false);
        assert!(script.watchdog_restart(live_run(&script), None, Action::Restart));
        assert!(!end_with_restart(&mut script, false));
        let restart = script.ready_restart().expect("ready to start again");
        assert_eq!(restart.account, None);
    }

    #[gpui::test]
    fn a_watchdog_fire_is_ignored_while_a_script_dialog_waits(cx: &mut gpui::TestAppContext) {
        let mut script = running("main", false);
        let run = live_run(&script);
        cx.update(|cx| {
            let view = cx.new(|cx| ScriptDialogs::new(|_| {}, cx));
            let changes = cx.observe(&view, |_, _| {});
            script.dialogs = Some(Dialogs {
                view,
                waiting: true,
                _changes: changes,
            });
        });
        assert!(script.watched().is_none());
        assert!(!script.watchdog_restart(run, Some(AccountId::of("main")), Action::Restart));
        assert!(!script.restarting());
    }

    #[test]
    fn a_run_keeps_going_only_for_the_character_it_started_on() {
        let (main, alt2) = (AccountId::of("main"), AccountId::of("alt2"));

        let mut started = preparing(Some("Main"));
        assert!(started.bind(&main));
        assert!(!started.bind(&alt2));

        let mut unidentified = preparing(None);
        assert!(unidentified.bind(&alt2));
        assert!(!unidentified.bind(&main));

        let mut ended = preparing(Some("main"));
        if let Some(loaded) = &mut ended.loaded {
            loaded.phase = Phase::Finished(Outcome::Stopped);
        }
        assert!(ended.bind(&alt2));
    }

    #[test]
    fn a_loaded_file_replaces_the_run_once_it_ends_and_starts_only_when_asked() {
        let farm = || Launch {
            entry: PathBuf::from("farm.ts"),
            inputs: Supplied::Values(Default::default()),
        };

        let mut idle = Script::default();
        idle.load(farm(), false);
        assert!(!idle.take_next(), "loading alone doesn't start the file");
        assert_eq!(idle.entry(), Some(&PathBuf::from("farm.ts")));
        assert!(!idle.stoppable());
        assert_eq!(idle.failure(), None);

        let mut running = preparing(None);
        running.load(farm(), true);
        assert!(!running.take_next());
        assert_eq!(running.entry(), Some(&PathBuf::from("hunt.ts")));
        assert!(running.stoppable());
        running.end(Outcome::Stopped, false);
        assert!(
            running.take_next(),
            "the file starts once the run has ended"
        );
        assert_eq!(running.entry(), Some(&PathBuf::from("farm.ts")));
        assert!(!running.take_next());

        let mut stopped = preparing(None);
        stopped.load(farm(), true);
        stopped.end(Outcome::Stopped, false);
        assert!(
            stopped.can_stop(),
            "the file waiting to replace the run can be stopped"
        );
        stopped.hold_next();
        assert!(!stopped.can_stop());

        let mut reading = Script::default();
        reading.load(farm(), true);
        assert!(reading.take_next());
        reading.checking = Some((Purpose::Start, Task::ready(())));
        assert!(
            reading.can_stop(),
            "a start still reading its inputs can be stopped"
        );
        reading.checking = Some((Purpose::Fill, Task::ready(())));
        assert!(!reading.can_stop());
        assert!(
            !stopped.take_next(),
            "Stop during the handoff keeps the file idle"
        );
        assert_eq!(stopped.entry(), Some(&PathBuf::from("farm.ts")));
    }

    #[test]
    fn a_file_without_inputs_has_none_to_edit_until_another_loads() {
        let launch = |entry: &str| Launch {
            entry: PathBuf::from(entry),
            inputs: Supplied::Values(Default::default()),
        };
        let declares = |inputs| {
            Ok(Declared {
                meta: Default::default(),
                inputs,
            })
        };

        let mut script = Script::default();
        assert!(!script.has_inputs(), "nothing is loaded");
        script.load(launch("farm.ts"), false);
        script.take_next();
        assert!(script.has_inputs(), "the file hasn't been read yet");
        let issued = script.next_read();
        script.read(Path::new("farm.ts"), &declares(Ok(None)), issued);
        assert!(!script.has_inputs());

        let stale = script.next_read();
        let issued = script.next_read();
        script.read(
            Path::new("farm.ts"),
            &Ok(crate::scripting::extract(
                "farm.ts",
                Path::new("farm.ts"),
                r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#,
            )
            .unwrap()),
            issued,
        );
        assert!(script.has_inputs(), "inputs added to the file show up");
        script.read(Path::new("farm.ts"), &declares(Ok(None)), stale);
        assert!(script.has_inputs(), "an older read doesn't win");

        script.load(launch("hunt.ts"), false);
        assert!(script.has_inputs());
        let issued = script.next_read();
        script.read(Path::new("hunt.ts"), &declares(Err("bad".into())), issued);
        assert!(script.has_inputs(), "invalid inputs still show their error");
    }

    #[gpui::test]
    fn start_uses_saved_inputs_and_restart_reruns_the_last_launch(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder = std::env::temp_dir().join(format!(
            "mira-start-inputs-{:x}",
            u64::from_ne_bytes(random)
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, "").unwrap();
        let values = |kills: u64| {
            serde_json::json!({ "kills": kills })
                .as_object()
                .unwrap()
                .clone()
        };
        cx.update(|cx| {
            script_inputs::init(folder.join("inputs.json"), cx);
            script_inputs::save(&hunt, values(10), cx);
            let mut script = Script::default();
            script.load(
                Launch {
                    entry: hunt.clone(),
                    inputs: script_inputs::saved(&hunt, cx),
                },
                false,
            );
            script.take_next();

            script_inputs::save(&hunt, values(50), cx);
            assert_eq!(
                script.start_launch(cx).map(|launch| launch.inputs),
                Some(Supplied::Values(values(50)))
            );

            script_inputs::save(&hunt, values(3), cx);
            let queued = Supplied::Values(values(25));
            script.loaded = Some(Loaded {
                launch: Launch {
                    entry: hunt.clone(),
                    inputs: queued.clone(),
                },
                character: None,
                phase: Phase::Finished(Outcome::Failed {
                    message: "no monsters".into(),
                    stack: None,
                }),
                since: Instant::now(),
            });
            assert_eq!(
                script.rerun().map(|launch| launch.inputs),
                Some(queued),
                "a restart reruns the queue entry's own inputs"
            );
            assert_eq!(
                script.start_launch(cx).map(|launch| launch.inputs),
                Some(Supplied::Values(values(3)))
            );
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
