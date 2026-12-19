use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};

use super::{
    RuffleView,
    inputs_dialog::{InputsDialog, InputsEvent, Preflight, Purpose, preflight},
    inputs_form::{self, Read},
    script_dialog::ScriptDialogs,
};
use crate::{
    accounts::AccountId,
    automation::{
        sign_in::Status,
        watchdog::{Action, Fired},
    },
    bridge::BridgeError,
    packages,
    packages::is_skua_script,
    ruffle::{Command, Msg},
    script_inputs::{self, Declared, Supplied},
    scripting::{Launch, Level, Limits, Outcome, Run, ScriptExecution, SkuaDiscovery},
    tabs::{
        jobs::{
            Effect, Event, JobRequest, Jobs, Queue, RetreatId, RunEvent, ScriptPhase, ScriptStatus,
            Tab,
        },
        queue::{Entry, EntryId},
        script_catalog,
    },
};

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Finished;

impl EventEmitter<Finished> for RuffleView {}

#[derive(Default)]
pub(super) struct Script {
    jobs: Jobs<Run>,
    activity: Option<SharedString>,
    dialogs: Option<Dialogs>,
    inputs: Option<Inputs>,
    declares: Option<(PathBuf, bool)>,
    pub(super) loading_options: Option<Task<()>>,
    reads: u64,
    walk: Option<Walk>,
    close_timeout: Option<Task<()>>,
}

struct Walk {
    id: RetreatId,
    arrived: async_channel::Receiver<Result<bool, BridgeError>>,
    _arriving: Task<()>,
}

impl Drop for Walk {
    fn drop(&mut self) {
        self.arrived.close();
    }
}

struct Inputs {
    view: Entity<InputsDialog>,
    _events: Subscription,
}

struct Dialogs {
    view: Entity<ScriptDialogs>,
    _changes: Subscription,
}

impl Script {
    pub(super) fn disable(&mut self, cx: &mut App) -> Option<PathBuf> {
        self.walk = None;
        self.activity = None;
        self.forget_reads();
        if let Some(inputs) = self.inputs.take() {
            inputs.view.update(cx, |view, cx| view.close(cx));
        }
        if let Some(dialogs) = self.dialogs.take() {
            dialogs.view.update(cx, |view, cx| view.end(cx));
        }
        if let Some(run) = self.jobs.run() {
            run.refuse_game_calls();
            run.stop();
        }
        self.jobs.disable()
    }

    pub(super) fn status(&self) -> &Arc<ScriptStatus> {
        self.jobs.status()
    }

    pub(super) fn has_account_request(&self) -> bool {
        self.jobs.has_account_request()
    }

    pub(super) fn entry(&self) -> Option<&PathBuf> {
        self.jobs.script()
    }

    pub(super) fn entries(&self) -> Vec<Entry> {
        self.jobs.entries()
    }

    pub(super) fn entry_ids(&self) -> impl Iterator<Item = EntryId> {
        self.jobs.ids()
    }

    pub(super) fn has_inputs(&self) -> bool {
        let Some(entry) = self.jobs.upcoming() else {
            return false;
        };
        match &self.declares {
            Some((read, declares)) if read == entry => *declares,
            _ => true,
        }
    }

    fn next_read(&mut self) -> u64 {
        self.loading_options = None;
        self.reads += 1;
        self.reads
    }

    fn forget_reads(&mut self) {
        self.next_read();
    }

    fn latest(&self, issued: u64) -> bool {
        issued == self.reads
    }

    fn read(&mut self, entry: &Path, declares: bool, issued: u64) -> bool {
        if !self.latest(issued) || self.jobs.upcoming().is_none_or(|path| path != entry) {
            return false;
        }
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

    pub(super) fn dialogs(&self) -> Option<Entity<ScriptDialogs>> {
        Some(self.dialogs.as_ref()?.view.clone())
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

pub(super) fn failure(outcome: &Outcome) -> Option<SharedString> {
    ScriptPhase::ended(outcome)
        .failure()
        .map(|message| SharedString::from(message.to_owned()))
}

#[derive(Debug, PartialEq)]
pub(crate) enum Unready {
    Broken,
    DotnetUnavailable,
    Inputs,
}

pub(crate) fn ready_to_run(read: &Read, saved: &Supplied) -> Result<Supplied, Unready> {
    let definition = read
        .as_ref()
        .map_err(|error| match error {
            inputs_form::InputError::DotnetUnavailable(_) => Unready::DotnetUnavailable,
            inputs_form::InputError::Script(..) => Unready::Broken,
        })?
        .inputs
        .as_ref()
        .map_err(|_| Unready::Broken)?;
    let Some(definition) = definition else {
        return Ok(saved.clone());
    };
    let Supplied::Values(values) = saved else {
        return Err(Unready::Inputs);
    };
    definition
        .resolve(values)
        .map(Supplied::Values)
        .map_err(|_| Unready::Inputs)
}

impl RuffleView {
    fn tab(&self) -> Tab {
        Tab {
            now: Instant::now(),
            online: self.online(),
            safe: self.automation.scripts().safe_start_stop,
        }
    }

    pub(super) fn closing(&self) -> bool {
        self.script.close_timeout.is_some()
    }

    pub(super) fn defer_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closing() {
            return true;
        }
        let tab = self.tab();
        if !tab.online || !tab.safe || !self.ensure_player(cx) {
            return false;
        }
        self.script.close_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSE_TIMEOUT).await;
            let _ = this.update(cx, |_, cx| cx.emit(super::TabRequest::Close));
        }));
        self.script.forget_reads();
        let effects = self.script.jobs.handle(Event::Close, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
        true
    }

    fn script_event(&mut self, event: Event<Run>, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) && !matches!(event, Event::RunEnded(_)) {
            return;
        }
        let tab = self.tab();
        let effects = self.script.jobs.handle(event, &tab);
        self.carry_out(effects, cx);
        if self.script.jobs.ready_to_close(&tab) {
            cx.emit(super::TabRequest::Close);
        }
    }

    fn carry_out(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        let mut effects = VecDeque::from(effects);
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::Check { id, script } => self.check_start(id, script, cx),
                Effect::Unask => {
                    if let Some(inputs) = &self.script.inputs {
                        inputs.view.update(cx, |view, cx| view.close(cx));
                    }
                }
                Effect::Retreat(walk) => self.retreat(walk, cx),
                Effect::Recall(walk) => drop(self.script.walk.take_if(|sent| sent.id == walk)),
                Effect::Launch(launch) => {
                    if !self.ensure_player(cx) {
                        return;
                    }
                    let run = self.launch(launch, cx);
                    let launched = Event::Launched(run);
                    effects.extend(self.script.jobs.handle(launched, &self.tab()));
                }
                Effect::Stop => {
                    if let Some(run) = self.script.jobs.run() {
                        run.stop();
                    }
                }
                Effect::Refuse => {
                    if let Some(run) = self.script.jobs.run() {
                        run.refuse_game_calls();
                    }
                }
                Effect::Relog => self.session.relog(),
                Effect::Log(script, event) => self.log_run(&script, event, cx),
                Effect::Ended { outcome, .. } => {
                    let close_tab = matches!(
                        outcome,
                        Outcome::Exited {
                            close_tab: true,
                            ..
                        }
                    );
                    if matches!(outcome, Outcome::Completed | Outcome::Exited { .. }) {
                        cx.emit(Finished);
                    }
                    if close_tab {
                        cx.emit(super::TabRequest::Close);
                    }
                }
                Effect::Return {
                    account,
                    pending_jobs,
                } => {
                    cx.emit(super::TabRequest::Return {
                        account,
                        pending_jobs,
                    });
                }
            }
        }
    }

    pub(crate) fn load_script(&mut self, entry: PathBuf, start: bool, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        if is_skua_script(&entry) {
            self.script.forget_reads();
            self.script.declares = None;
        }
        let load = Event::Load {
            script: entry.clone(),
            start,
        };
        let effects = self.script.jobs.handle(load, &self.tab());
        let checks = effects
            .iter()
            .any(|effect| matches!(effect, Effect::Check { .. }));
        self.carry_out(effects, cx);
        if !checks {
            self.check_inputs(entry, Purpose::Fill, cx);
        }
        self.changed(cx);
    }

    pub(super) fn edit_inputs(&mut self, cx: &mut Context<Self>) {
        if self.script.asking_inputs(cx) || self.script.loading_options.is_some() {
            return;
        }
        if let Some(entry) = self.script.jobs.upcoming().cloned() {
            self.check_inputs(entry, Purpose::Edit, cx);
        }
    }

    pub(super) fn request_start(&mut self, cx: &mut Context<Self>) {
        self.script_event(Event::Start { again: false }, cx);
        self.changed(cx);
    }

    pub(super) fn retry_script(&mut self, cx: &mut Context<Self>) {
        if !self.script.status().can_retry {
            return;
        }
        self.script_event(Event::Start { again: true }, cx);
        self.changed(cx);
    }

    pub(crate) fn start_script(&mut self, launch: Launch, cx: &mut Context<Self>) {
        self.script_event(Event::Run(launch), cx);
        self.changed(cx);
    }

    fn check_start(&mut self, id: EntryId, entry: PathBuf, cx: &mut Context<Self>) {
        self.read_inputs(
            entry,
            SkuaDiscovery::Explicit,
            cx,
            move |this, entry, read, _, cx| {
                let saved = script_inputs::saved(&entry, cx);
                let inputs = match ready_to_run(&read.0, &saved) {
                    Ok(inputs) => Some(inputs),
                    Err(Unready::Inputs) => None,
                    Err(Unready::Broken | Unready::DotnetUnavailable) => Some(saved),
                };
                this.script_event(Event::Checked { id, inputs }, cx);
                if this.script.jobs.asking(id) {
                    this.ask_inputs(entry, read, Purpose::Start, cx);
                }
                this.changed(cx);
            },
        );
    }

    fn check_inputs(&mut self, entry: PathBuf, purpose: Purpose, cx: &mut Context<Self>) {
        let options = is_skua_script(&entry);
        self.read_inputs(
            entry,
            SkuaDiscovery::Automatic,
            cx,
            move |this, entry, read, latest, cx| {
                if !latest || this.script.jobs.upcoming() != Some(&entry) {
                    return;
                }
                if (purpose == Purpose::Edit && (options || declares_inputs(&read.0)))
                    || preflight(&read.0, &script_inputs::saved(&entry, cx)) == Preflight::Ask
                {
                    this.ask_inputs(entry, read, purpose, cx);
                }
            },
        );
    }

    pub(crate) fn check_script_inputs(
        &self,
        entry: PathBuf,
        cx: &mut App,
    ) -> impl Future<Output = Option<Read>> + use<> {
        let read = inputs_form::read_for_tab(
            entry,
            self.session.exit.clone(),
            SkuaDiscovery::Explicit,
            cx,
        );
        async move { read.await.map(|(read, _)| read) }
    }

    fn read_inputs(
        &mut self,
        entry: PathBuf,
        discovery: SkuaDiscovery,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, inputs_form::Inspected, bool, &mut Context<Self>)
        + 'static,
    ) {
        if !self.player_running() {
            return;
        }
        let issued = self.script.next_read();
        let preview = discovery == SkuaDiscovery::Automatic && is_skua_script(&entry);
        let read =
            inputs_form::read_for_tab(entry.clone(), self.session.exit.clone(), discovery, cx);
        let task = cx.spawn(async move |this, cx| {
            let Some(read) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.ensure_player(cx) {
                    return;
                }
                let latest = this.script.latest(issued);
                let finished = latest && this.script.loading_options.take().is_some();
                let declares = read.1.is_some() || declares_inputs(&read.0);
                if this.script.read(&entry, declares, issued) || finished {
                    this.changed(cx);
                }
                then(this, entry, read, latest, cx)
            });
        });
        if preview {
            self.script.loading_options = Some(task);
            self.changed(cx);
        } else {
            task.detach();
        }
    }

    fn ask_inputs(
        &mut self,
        entry: PathBuf,
        read: inputs_form::Inspected,
        purpose: Purpose,
        cx: &mut Context<Self>,
    ) {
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
        let running = self.script.status().running;
        let view = cx.new(|cx| {
            let preset = self.script.jobs.preset();
            let mut dialog = InputsDialog::new(entry, read, purpose, running, cx);
            if running && let Some(id) = preset {
                dialog.running_preset = script_inputs::inputs(dialog.script(), cx)
                    .and_then(|i| i.preset(id))
                    .map(|p| p.name.clone());
            }
            dialog
        });
        let events = cx.subscribe(&view, |this, view, event: &InputsEvent, cx| {
            let entry = view.read(cx).script().clone();
            match event {
                InputsEvent::Start(values) if this.script.entry() == Some(&entry) => {
                    let inputs = Supplied::Values(values.clone());
                    this.start_script(Launch { entry, inputs }, cx);
                }
                InputsEvent::Start(_) => {}
                InputsEvent::Closed => {
                    this.script_event(Event::Unasked(entry), cx);
                    this.changed(cx);
                }
            }
        });
        self.script.inputs = Some(Inputs {
            view,
            _events: events,
        });
        self.changed(cx);
    }

    fn retreat(&mut self, walk: RetreatId, cx: &mut Context<Self>) {
        let (moved, arrived) = async_channel::bounded(1);
        self.command(Command::Retreat(moved));
        let span = self.span.clone();
        let answer = arrived.clone();
        let arriving = cx.spawn(async move |this, cx| {
            let failed = match answer.recv().await {
                Ok(Err(error)) => {
                    span.in_scope(|| tracing::warn!(%error, "couldn't move somewhere safe"));
                    Some(error.to_string())
                }
                Ok(Ok(_)) => None,
                Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.closing() {
                            cx.emit(super::TabRequest::Close);
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.script_event(Event::Retreated { walk, failed }, cx);
                this.changed(cx);
            });
        });
        self.script.walk = Some(Walk {
            id: walk,
            arrived,
            _arriving: arriving,
        });
    }

    pub(super) fn log_run(&self, entry: &Path, event: RunEvent, cx: &mut Context<Self>) {
        let script = script_catalog::name(entry, cx);
        self.script_log
            .update(cx, |log, cx| log.run(script, event, cx));
    }

    fn launch(&mut self, launch: Launch, cx: &mut Context<Self>) -> Result<Run, String> {
        if self.session.closing() {
            return Err("The tab is closing.".into());
        }
        #[cfg(test)]
        if launch.entry.ends_with(tests::UNLAUNCHABLE) {
            return Err("couldn't spawn the script thread".into());
        }
        let entry = launch.entry.clone();
        script_catalog::refresh(&entry, cx);
        let inbox = self.session.inbox();
        let path = entry.clone();
        let (finished, outcome) = async_channel::bounded(1);
        let (asks, asked) = async_channel::unbounded();
        let installed = packages::packages(cx).read(cx).root().to_owned();
        let sink = self.script_log.read(cx).sink();
        let started = self.span.in_scope(|| {
            Run::start(
                ScriptExecution {
                    launch,
                    packages: installed,
                    limits: Limits::default(),
                    log: Box::new(move |level, message| {
                        match level {
                            Level::Debug => tracing::debug!(target: "mira::script", "{message}"),
                            Level::Info => tracing::info!(target: "mira::script", "{message}"),
                            Level::Warn => tracing::warn!(target: "mira::script", "{message}"),
                            Level::Error => tracing::error!(target: "mira::script", "{message}"),
                        }
                        sink.push(level, message);
                    }),
                    player: Box::new(move |message| inbox.post(Msg::Script(message))),
                    dialogs: Box::new(move |message| {
                        let _ = asks.try_send(message);
                    }),
                },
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
        match started {
            Ok((run, skua_inputs, worker)) => {
                worker.track((), None, cx);
                let updates = Self::watch_activity(&run, cx);
                let dialogs = self.script_dialogs(cx);
                dialogs.update(cx, |dialogs, cx| dialogs.start(entry.clone(), asked, cx));
                let inputs = match skua_inputs {
                    Some(inputs) => Some((entry, self.script.next_read(), inputs)),
                    None => {
                        self.read_inputs(entry, SkuaDiscovery::Automatic, cx, |_, _, _, _, _| {});
                        None
                    }
                };
                cx.spawn(async move |this, cx| {
                    if let Some((entry, issued, inputs)) = inputs
                        && let Ok(declares) = inputs.await
                    {
                        let _ = this.update(cx, |this, cx| {
                            if this.script.read(&entry, declares, issued) {
                                this.changed(cx);
                            }
                        });
                    }
                    let outcome = outcome.recv().await.unwrap_or_else(|_| Outcome::Failed {
                        message: "The script stopped without reporting how it ended.".into(),
                        stack: None,
                    });
                    drop(updates);
                    let _ = this.update(cx, |this, cx| this.script_ended(outcome, cx));
                })
                .detach();
                Ok(run)
            }
            Err(error) => {
                self.span.in_scope(|| {
                    tracing::warn!(
                        target: "mira::script",
                        path = %entry.display(),
                        %error,
                        "couldn't start the script"
                    )
                });
                Err(error.to_string())
            }
        }
    }

    pub(super) fn script_activity(&self) -> Option<SharedString> {
        self.script
            .activity
            .clone()
            .filter(|_| self.watched_run().is_some())
    }

    fn watch_activity(run: &Run, cx: &mut Context<Self>) -> Task<()> {
        let mut messages = run.activity.clone();
        cx.spawn(async move |this, cx| {
            while messages.changed().await.is_ok() {
                let next = messages.borrow_and_update().clone().map(SharedString::from);
                let result = this.update(cx, |this, cx| {
                    if this.script.activity == next {
                        return;
                    }
                    this.script.activity = next;
                    if this.watched_run().is_some() {
                        cx.emit(super::Changed::Activity);
                        cx.notify();
                    }
                });
                if result.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        })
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
            if this.script.jobs.ask(view.read(cx).waiting()) {
                this.changed(cx);
            }
        });
        self.script.dialogs = Some(Dialogs {
            view: view.clone(),
            _changes: changes,
        });
        view
    }

    fn script_ended(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        self.script.activity = None;
        if self.session.closing() {
            return;
        }
        if let Some(dialogs) = &self.script.dialogs {
            dialogs.view.update(cx, |dialogs, cx| dialogs.end(cx));
        }
        self.script_event(Event::RunEnded(outcome), cx);
        self.changed(cx);
    }

    pub(super) fn edit_queue(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue)) {
        if !self.ensure_player(cx) {
            return;
        }
        let effects = self.script.jobs.edit(edit, &self.tab());
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    #[cfg(test)]
    pub(super) fn queue_script(
        &mut self,
        script: PathBuf,
        values: crate::script_inputs::Values,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_script(
            JobRequest {
                script,
                values,
                replace,
                claim: None,
            },
            cx,
        );
    }

    pub(super) fn withdraw_script(&mut self, id: EntryId, cx: &mut Context<Self>) -> bool {
        if !self.ensure_player(cx) {
            return false;
        }
        let effects = self.script.jobs.withdraw(id, &self.tab());
        self.carry_out(effects, cx);
        self.changed(cx);
        self.script.jobs.needs_login()
    }

    pub(super) fn enqueue_script(&mut self, request: JobRequest, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        let tab = self.tab();
        let effects = self.script.jobs.enqueue(request, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    pub(super) fn signing_in(
        &mut self,
        account: AccountId,
        pending_jobs: Queue,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tab();
        let mut effects = self.script.jobs.handle(Event::SigningIn(account), &tab);
        if pending_jobs.next().is_some() {
            effects.extend(self.script.jobs.take(pending_jobs, &tab));
        }
        self.carry_out(effects, cx);
    }

    pub(super) fn connection_changed(&mut self, cx: &mut Context<Self>) {
        let event = match &self.status {
            Ok(Some(Status::Online { .. })) => Event::Online,
            status => Event::Offline {
                lost: matches!(status, Ok(Some(Status::Offline)))
                    && self.automation.scripts().restart_after_reconnect
                    && self.linked_account().is_some(),
            },
        };
        self.script_event(event, cx);
    }

    pub(crate) fn stop_script(&mut self, cx: &mut Context<Self>) {
        self.halt_script(cx);
        cx.emit(super::TabRequest::CancelLogin);
    }

    pub(super) fn halt_script(&mut self, cx: &mut Context<Self>) {
        self.script.forget_reads();
        self.script_event(Event::Stop, cx);
        self.changed(cx);
    }

    pub(super) fn skip_script(&mut self, cx: &mut Context<Self>) {
        self.script_event(Event::Skip, cx);
        self.changed(cx);
    }

    pub(super) fn watchdog_fired(&mut self, fired: Fired, cx: &mut Context<Self>) {
        if self.watched_run() != Some(fired.run) {
            return;
        }
        let action = match fired.action {
            Action::Relogin if !self.login_captured => Action::Restart,
            action => action,
        };
        self.script_event(Event::Watchdog { fired, action }, cx);
        self.changed(cx);
    }

    pub(super) fn bind_script(&mut self, player: &str, cx: &mut Context<Self>) {
        let published = self.script.status().clone();
        let identified = Event::Identified(AccountId::of(player));
        let effects = self.script.jobs.handle(identified, &self.tab());
        if effects.is_empty() && Arc::ptr_eq(&published, self.script.status()) {
            return;
        }
        for effect in &effects {
            if let Effect::Log(entry, RunEvent::CharacterChanged) = effect {
                self.span.in_scope(|| {
                    tracing::warn!(
                        target: "mira::script",
                        path = %entry.display(),
                        character = player,
                        "stopped the script because a different character signed in"
                    )
                });
            }
        }
        self.carry_out(effects, cx);
        self.changed(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::{
        super::{account_card, client, game_bar, scripts},
        *,
    };
    use crate::{
        accounts::{
            Account, account_settings,
            setups::{Assignment, Member, Setup, SetupId},
        },
        automation::watchdog::Trigger,
        domain::player::Identity,
        script_inputs::Values,
        scripting,
        tabs::{launches::Attention, queue},
    };

    #[test]
    fn a_script_with_an_error_or_unset_inputs_is_not_ready_to_run() {
        let read = |source: &str| -> Read {
            script_inputs::extract("hunt.ts", Path::new("hunt.ts"), source).map_err(|error| {
                inputs_form::InputError::Script("This script has an error", error.into_message())
            })
        };
        let saved = |kills: Option<u64>| {
            let values = kills
                .map(|kills| json!({ "kills": kills }))
                .unwrap_or(json!({}));
            Supplied::Values(values.as_object().unwrap().clone())
        };
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

        let runtime = inputs_form::InputError::DotnetUnavailable(scripting::RuntimeFailure::Setup(
            "Offline".into(),
        ));
        assert_eq!(
            ready_to_run(&Err(runtime), &saved(None)),
            Err(Unready::DotnetUnavailable)
        );
        assert_eq!(
            ready_to_run(
                &Err(inputs_form::InputError::Script(
                    "This script can't be read",
                    String::new()
                )),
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
        assert_eq!(
            ready_to_run(&read(kills), &saved(Some(5))),
            Ok(saved(Some(5)))
        );
        assert_eq!(
            ready_to_run(&read("export default function* () {}"), &saved(None)),
            Ok(saved(None))
        );
    }

    #[test]
    fn a_file_without_inputs_has_none_to_edit_until_another_loads() {
        let idle = Tab {
            now: Instant::now(),
            online: false,
            safe: false,
        };
        let load = |script: &str| Event::Load {
            script: script.into(),
            start: false,
        };
        let declares = |inputs| {
            declares_inputs(&Ok(Declared {
                meta: Default::default(),
                inputs,
            }))
        };

        let mut script = Script::default();
        assert!(!script.has_inputs(), "nothing is loaded");
        script.jobs.handle(load("farm.ts"), &idle);
        assert!(script.has_inputs(), "the file hasn't been read yet");
        let issued = script.next_read();
        script.read(Path::new("farm.ts"), declares(Ok(None)), issued);
        assert!(!script.has_inputs());

        let stale = script.next_read();
        let issued = script.next_read();
        let farm = Path::new("farm.ts");
        let definition = script_inputs::extract("farm.ts", farm, KILLS).unwrap();
        script.read(farm, declares(definition.inputs), issued);
        assert!(script.has_inputs(), "inputs added to the file show up");
        script.read(Path::new("farm.ts"), declares(Ok(None)), stale);
        assert!(script.has_inputs(), "an older read doesn't win");

        script.jobs.handle(load("hunt.ts"), &idle);
        assert!(script.has_inputs());
        let issued = script.next_read();
        script.read(Path::new("hunt.ts"), declares(Err("bad".into())), issued);
        assert!(script.has_inputs(), "invalid inputs still show their error");

        let issued = script.next_read();
        script.forget_reads();
        script.read(Path::new("hunt.ts"), false, issued);
        assert!(script.has_inputs(), "stopping invalidates the pending read");
    }

    #[gpui::test]
    fn reloading_a_skua_script_ignores_stale_input_checks(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let path = folder.join("daily.cs");
        std::fs::write(&path, "").unwrap();
        let pending = tab.update(cx, |tab, cx| {
            tab.load_script(path.clone(), false, cx);
            let issued = tab.script.next_read();
            tab.script.read(&path, false, issued);
            assert!(!tab.script.has_inputs());
            tab.script.next_read()
        });
        std::fs::write(&path, "// options added").unwrap();
        tab.update(cx, |tab, cx| {
            tab.load_script(path.clone(), false, cx);
            assert!(tab.script.has_inputs());
            tab.script.read(&path, false, pending);
            assert!(tab.script.has_inputs());
        });
        cx.run_until_parked();
        tab.read_with(cx, |tab, cx| assert!(!tab.script.asking_inputs(cx)));
        std::fs::remove_dir_all(folder).unwrap();
    }

    pub(super) const UNLAUNCHABLE: &str = "unlaunchable.ts";

    const DEFAULT_KILLS: &str =
        r#"export const inputs = { kills: { type: "number", label: "Kills", default: 5 } };"#;
    const KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

    const FOREVER: &str = r#"import { Effect } from "effect";
export default function* () {
  yield* Effect.never;
}
"#;

    fn scratch(name: &str) -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder =
            std::env::temp_dir().join(format!("mira-{name}-{:x}", u64::from_ne_bytes(random)));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn tab(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<RuffleView>, PathBuf, &mut gpui::VisualTestContext) {
        let folder = scratch("tab-script");
        cx.update(|cx| {
            mira_ui::init(cx);
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs.json"), cx);
            packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
        });
        let (tab, cx) = cx.add_window_view(RuffleView::detached);
        (tab, folder, cx)
    }

    fn account(username: &str) -> Account {
        Account {
            name: username.into(),
            username: username.into(),
            password: "hunter2".into(),
            server: None,
        }
    }

    fn online_as(name: &str) -> Status {
        Status::Online {
            server: None,
            player: Identity {
                name: name.into(),
                guild: None,
                level: Some(100),
                class: None,
            },
        }
    }

    fn kills(kills: u64) -> Values {
        json!({ "kills": kills }).as_object().unwrap().clone()
    }

    fn shown(tab: &RuffleView, cx: &App) -> Option<(String, ScriptPhase)> {
        let script = tab.summary(cx).script;
        let shown = script.shown.as_ref()?;
        Some((
            crate::scripting::catalog::file_name(&shown.entry),
            shown.phase.clone(),
        ))
    }

    fn logged(tab: &RuffleView, cx: &App) -> Vec<String> {
        let lines = tab.script_log.read(cx).page(None).lines;
        lines
            .into_iter()
            .map(|line| line.text.to_string())
            .collect()
    }

    fn fired(tab: &RuffleView, action: Action) -> Fired {
        Fired {
            run: tab.watched_run().expect("a live run"),
            trigger: Trigger::Stalled,
            action,
            minutes: 15,
        }
    }

    fn settle(
        tab: &Entity<RuffleView>,
        cx: &mut gpui::VisualTestContext,
        done: impl Fn(&RuffleView, &App) -> bool,
    ) {
        for _ in 0..1000 {
            cx.run_until_parked();
            if tab.read_with(cx, |tab, cx| done(tab, cx)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the tab never settled");
    }

    fn end_runs(tab: &Entity<RuffleView>, cx: &mut gpui::VisualTestContext) {
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        settle(tab, cx, |tab, _| tab.script.jobs.run().is_none());
    }

    fn starts(tab: &RuffleView, cx: &App) -> usize {
        let started = |line: &&String| line.starts_with("hunt.ts started");
        logged(tab, cx).iter().filter(started).count()
    }

    fn running_tab(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<RuffleView>, PathBuf, &mut gpui::VisualTestContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            tab.automation.update_scripts(|scripts| {
                scripts.safe_start_stop = false;
                scripts.restart_after_reconnect = true;
            });
        });
        (tab, folder, cx)
    }

    type Reply = async_channel::Sender<Result<bool, BridgeError>>;

    fn safe_tab(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<RuffleView>,
        PathBuf,
        std::sync::mpsc::Receiver<Msg>,
        &mut gpui::VisualTestContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let player = observe_retreats(&tab, cx);
        (tab, folder, player, cx)
    }

    fn observe_retreats(
        tab: &Entity<RuffleView>,
        cx: &mut impl gpui::AppContext,
    ) -> std::sync::mpsc::Receiver<Msg> {
        let (session, player) = crate::ruffle::Runtime::observed();
        tab.update(cx, |tab, _| {
            tab.session = session;
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = true);
        });
        player
    }

    fn walks(player: &std::sync::mpsc::Receiver<Msg>) -> Vec<Reply> {
        let retreat = |message| match message {
            Msg::Command(Command::Retreat(moved)) => Some(moved),
            _ => None,
        };
        player.try_iter().filter_map(retreat).collect()
    }

    fn with_no_inputs(entry: PathBuf) -> Launch {
        let inputs = Supplied::Values(Values::new());
        Launch { entry, inputs }
    }

    #[gpui::test]
    async fn player_failure_cancels_a_skua_input_check_before_the_exit_notification(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let read = tab.update(cx, |tab, cx| {
            let exit = tab.session.exit.clone();
            tab.session.exit.fail("Renderer failed");
            inputs_form::read_for_tab(folder.join("hunt.cs"), exit, SkuaDiscovery::Automatic, cx)
        });
        assert!(read.await.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_tab_cancels_its_pending_skua_input_check(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let read = tab.update(cx, |tab, cx| {
            let exit = tab.session.exit.clone();
            tab.shutdown();
            inputs_form::read_for_tab(folder.join("hunt.cs"), exit, SkuaDiscovery::Automatic, cx)
        });
        assert!(read.await.is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn quitting_stops_a_live_script_and_player_even_if_the_tab_is_retained(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.clone();
        let (tab, folder, cx) = running_tab(cx);
        let entry = folder.join("hunt.ts");
        std::fs::write(&entry, FOREVER).unwrap();
        let (runtime, player) = crate::ruffle::Runtime::observed();
        tab.update(cx, |tab, cx| {
            tab.session = runtime;
            tab.start_script(with_no_inputs(entry), cx);
        });
        assert!(tab.read_with(cx, |tab, _| tab.script.status().live));
        app.update(|cx| {
            crate::worker::on_quit(cx, move || {
                let messages: Vec<_> = player.try_iter().collect();
                assert!(messages.iter().any(|msg| matches!(msg, Msg::Stop)));
                assert!(
                    messages
                        .iter()
                        .any(|msg| matches!(msg, Msg::Script(scripting::ToPlayer::Ended(_))))
                );
            })
        });
        app.quit();
        drop(tab);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn in_skua_test_process() -> bool {
        use std::{env, process::Command, thread};

        // Skua keeps one home and cache for the process. This fixture deletes both.
        const CHILD: &str = "MIRA_SKUA_LAUNCH_TEST";
        if env::var_os(CHILD).is_none() {
            let test = thread::current();
            let status = Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", test.name().unwrap()])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return false;
        }
        true
    }

    fn skua_scripts(folder: &Path) -> PathBuf {
        let scripts = folder.join("Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let resources = std::env::current_dir().unwrap().join("target/Resources");
        scripting::init_skua_runner(
            crate::packages::dotnet::init(&resources, folder.join("private"), Default::default()),
            folder.to_owned(),
            folder.join("packages"),
            folder.join("cache"),
        );
        scripts
    }

    #[gpui::test]
    #[ignore = "needs scripts/build-skua"]
    fn skua_launch_reads_options_once_and_picks_up_changed_includes(cx: &mut gpui::TestAppContext) {
        use std::fs;

        if !in_skua_test_process() {
            return;
        }
        let (tab, folder, cx) = running_tab(cx);
        let scripts = skua_scripts(&folder);
        let entry = scripts.join("Hunt.cs");
        let helper = scripts.join("Settings.cs");
        let reads = folder.join("reads");
        let hunt = "//cs_include Settings.cs
public class Hunt : Settings { public void ScriptMain(IScriptInterface bot) {} }";
        fs::write(&entry, hunt).unwrap();
        let unavailable = format!(
            r#"public class Settings {{
    public Settings() {{
        File.AppendAllText(@"{}", "x");
        throw new InvalidOperationException("Options unavailable");
    }}
}}"#,
            reads.display()
        );
        fs::write(&helper, unavailable).unwrap();
        let launch = Launch {
            entry: entry.clone(),
            inputs: Supplied::StoreUnreadable,
        };
        tab.update(cx, |tab, cx| tab.start_script(launch, cx));
        let failed = |tab: &RuffleView, cx: &App| {
            matches!(shown(tab, cx), Some((_, ScriptPhase::Failed(_))))
        };
        settle(&tab, cx, failed);
        assert_eq!(fs::read_to_string(reads).unwrap(), "x");
        assert!(!tab.read_with(cx, |tab, _| tab.script.has_inputs()));

        let available = r#"public class Settings {
    public List<IOption> Options = new() { new Option<bool>("Collect", "Collect", "", true) };
}"#;
        fs::write(&helper, available).unwrap();
        let invalid = json!({ "Collect": 3 }).as_object().unwrap().clone();
        tab.update(cx, |tab, cx| {
            script_inputs::save(&entry, invalid, cx);
            let inputs = script_inputs::saved(&entry, cx);
            tab.start_script(Launch { entry, inputs }, cx);
        });
        settle(&tab, cx, failed);
        tab.update(cx, |tab, cx| {
            assert!(tab.script.has_inputs());
            let shown = shown(tab, cx).unwrap();
            let failure = shown.1.failure().unwrap();
            assert!(failure.contains("Collect"), "{failure}");
            tab.request_start(cx);
        });
        settle(&tab, cx, |tab, cx| tab.script.asking_inputs(cx));
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_beats_a_script_reply_dropped_during_teardown(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        let farm = folder.join("farm.ts");
        std::fs::write(
            &hunt,
            r#"import { Player } from "mira";
export default function* () { yield* Player.getMap(); }"#,
        )
        .unwrap();
        std::fs::write(&farm, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.queue_script(hunt, Values::new(), false, cx);
            tab.queue_script(farm, Values::new(), false, cx);
        });
        let call = loop {
            if let Msg::Script(call @ scripting::ToPlayer::Call(_)) =
                player.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                break call;
            }
        };
        tab.read_with(cx, |tab, _| {
            tab.session
                .fail_with_pending_call(call, anyhow::anyhow!("Renderer failed"))
        });
        settle(&tab, cx, |tab, _| {
            tab.script.jobs.run().is_none() || tab.script.status().waiting == 0
        });
        tab.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx)
        });
        tab.read_with(cx, |tab, cx| {
            assert_eq!(tab.script.status().waiting, 1);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            let log = tab.script_log.read(cx).page(None);
            let stop = log.lines.last().unwrap();
            assert_eq!(stop.text, "hunt.ts stopped because the player failed");
            assert_eq!(stop.detail.as_deref(), Some("Renderer failed"));
            assert_eq!(log.lines.len(), 2);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_while_asking_for_inputs_does_not_log_a_stop(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| tab.load_script(hunt, true, cx));
        settle(&tab, cx, |tab, cx| tab.script.asking_inputs(cx));
        tab.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx);
            assert!(!tab.script.asking_inputs(cx));
            assert!(logged(tab, cx).is_empty());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_prevents_a_buffered_retreat_from_launching(cx: &mut gpui::TestAppContext) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(hunt, kills(7), false, cx);
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            walks(&player).pop().unwrap().try_send(Ok(true)).unwrap();
            tab.session.exit.fail("Renderer failed");
        });
        cx.run_until_parked();
        tab.read_with(cx, |tab, cx| {
            assert!(tab.script.jobs.run().is_none());
            assert_eq!(tab.script.status().waiting, 1);
            let rows = tab.script.entries();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].values, Some(kills(7)));
            assert!(matches!(
                rows[0].state,
                queue::State::Ended {
                    outcome: Outcome::Stopped,
                    ..
                }
            ));
            assert!(rows[1].waiting());
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert_eq!(
                logged(tab, cx).last().unwrap(),
                "hunt.ts stopped because the player failed"
            );
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_cancels_a_pending_start_and_blocks_new_work(cx: &mut gpui::TestAppContext) {
        let (tab, _, player, cx) = safe_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.queue_script("farm.ts".into(), Values::default(), false, cx);
            let walk = walks(&player).pop().unwrap();
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Starting))
            );
            tab.player_failed("Renderer failed".into(), cx);
            assert!(walk.try_send(Ok(true)).is_err());
            assert_eq!(
                logged(tab, cx).last().unwrap(),
                "hunt.ts stopped because the player failed"
            );

            tab.start_script(with_no_inputs("unasked.ts".into()), cx);
            tab.load_script("replacement.ts".into(), true, cx);
            tab.edit_queue(cx, Queue::play);
            tab.toggle_script(cx);
            tab.command(Command::OpenBank);
            assert!(!player.try_iter().any(|msg| matches!(msg, Msg::Command(_))));
            let status = tab.script.status();
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert!(!status.playing && !status.running && !status.can_skip);
            assert_eq!(status.waiting, 1);
            assert!(crate::remote::sent(tab, cx).get("actions").is_none());
        });
    }

    #[gpui::test]
    fn player_failure_stops_a_live_run_without_restarting_or_advancing(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.queue_script(hunt, Values::new(), false, cx);
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            let late = fired(tab, Action::Restart);
            assert!(offers(&crate::remote::sent(tab, cx), "replace"));
            tab.player_failed("Renderer failed".into(), cx);
            let log = tab.script_log.read(cx).page(None);
            let stop = log.lines.last().unwrap();
            assert_eq!(stop.text, "hunt.ts stopped because the player failed");
            assert_eq!(stop.detail.as_deref(), Some("Renderer failed"));
            tab.watchdog_fired(late, cx);
            assert!(tab.watched_run().is_none());
            assert!(tab.seat.viewer().get("main").is_none());
            assert!(crate::remote::sent(tab, cx).get("actions").is_none());
        });
        settle(&tab, cx, |_, _| {
            player
                .try_iter()
                .any(|msg| matches!(msg, Msg::Script(crate::scripting::ToPlayer::Ended(_))))
        });
        tab.read_with(cx, |tab, cx| {
            let status = tab.script.status();
            assert!(!status.engaged && !status.keeps && !status.live && !status.playing);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
            assert_eq!(status.waiting, 1);
            assert_eq!(starts(tab, cx), 1);
            assert_eq!(logged(tab, cx).len(), 2);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn leaving_the_retreat_before_a_run_ends_the_walk(cx: &mut gpui::TestAppContext) {
        let (tab, _, player, cx) = safe_tab(cx);
        type Way = fn(&mut RuffleView, &mut Context<RuffleView>);
        let ways: [(&str, Way); 5] = [
            ("Stop", |tab, cx| tab.stop_script(cx)),
            ("loading another file", |tab, cx| {
                tab.load_script("farm.ts".into(), false, cx)
            }),
            ("Skip", |tab, cx| tab.skip_script(cx)),
            ("a lost connection", |tab, cx| {
                tab.signed_in(Status::Offline, cx)
            }),
            ("another character signing in", |tab, cx| {
                tab.signed_in(online_as("alt"), cx)
            }),
        ];
        for (way, leave) in ways {
            tab.update(cx, |tab, cx| {
                tab.signed_in(online_as("main"), cx);
                tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            });
            let walk = walks(&player)
                .pop()
                .expect("the tab retreats before the run");
            assert!(!walk.is_closed(), "the player walks until {way}");
            let over = tab.update(cx, |tab, cx| {
                leave(tab, cx);
                walk.is_closed()
            });
            assert!(over, "the player still walks after {way}");
        }
    }

    #[gpui::test]
    fn the_walk_after_a_run_is_over_by_the_time_the_next_run_launches(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let (quick, hunt) = (folder.join("quick.ts"), folder.join("hunt.ts"));
        std::fs::write(&quick, "export default function* () {}").unwrap();
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        let leaving = Some(("quick.ts".into(), ScriptPhase::Stopping));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == leaving);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");
        let (launched, over) = tab.update(cx, |tab, cx| {
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.start_script(with_no_inputs(hunt), cx);
            (tab.script.jobs.run().is_some(), walk.is_closed())
        });
        end_runs(&tab, cx);
        assert!(launched, "a tab not set to retreat launches at once");
        assert!(over, "hunt.ts launched while the player still walked");
    }

    #[gpui::test]
    fn closing_during_the_walk_after_a_run_records_how_the_run_ended(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        let leaving = Some(("quick.ts".into(), ScriptPhase::Stopping));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == leaving);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");

        let walking = tab.read_with(cx, |tab, cx| tab.closed(cx));
        walk.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        let arrived = tab.read_with(cx, |tab, cx| tab.closed(cx));

        let phase = arrived.as_ref().map(|script| &script.shown.phase);
        assert_eq!(phase, Some(&ScriptPhase::Finished));
        assert_eq!(
            walking, arrived,
            "the walk changes what a closed tab leaves"
        );
    }

    #[gpui::test]
    fn a_file_loaded_to_start_keeps_the_result_it_showed_if_the_start_never_begins(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let asks = format!("{KILLS}\nexport default function* () {{}}");
        std::fs::write(&hunt, &asks).unwrap();
        std::fs::write(&farm, &asks).unwrap();
        tab.update(cx, |tab, cx| {
            let inputs = Supplied::Values(kills(5));
            let entry = hunt.clone();
            tab.start_script(Launch { entry, inputs }, cx);
        });
        let finished = Some(("hunt.ts".into(), ScriptPhase::Finished));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == finished);
        let result = |tab: &RuffleView, cx: &App| tab.summary(cx).script.shown.clone();
        let earlier = tab.update(cx, |tab, cx| {
            let earlier = result(tab, cx);
            tab.load_script(hunt, true, cx);
            earlier
        });
        cx.run_until_parked();
        let (asked, same) = tab.update(cx, |tab, cx| {
            let asked = tab.script.asking_inputs(cx);
            tab.stop_script(cx);
            let same = result(tab, cx);
            tab.load_script(farm, true, cx);
            (asked, same)
        });
        cx.run_until_parked();
        let (asked_other, other) = tab.update(cx, |tab, cx| {
            let asked = tab.script.asking_inputs(cx);
            tab.stop_script(cx);
            (asked, shown(tab, cx))
        });
        assert!(asked && asked_other, "both starts ask for the kills");
        assert!(earlier.is_some());
        assert_eq!(same, earlier, "hunt.ts lost the result it showed");
        let loaded = Some(("farm.ts".into(), ScriptPhase::Loaded));
        assert_eq!(other, loaded, "farm.ts stays loaded");
    }

    #[gpui::test]
    fn the_player_walks_after_a_run_when_the_next_in_the_list_fails_to_launch(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(quick, Values::default(), false, cx);
            tab.queue_script(folder.join(UNLAUNCHABLE), Values::default(), false, cx);
        });
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        settle(&tab, cx, |tab, cx| {
            shown(tab, cx).is_some_and(|(file, _)| file == UNLAUNCHABLE)
        });

        let after = walks(&player);
        let walking = tab.read_with(cx, shown);
        for walk in &after {
            walk.try_send(Ok(true)).unwrap();
        }
        cx.run_until_parked();

        assert_eq!(after.len(), 1, "walks asked for after quick.ts ran");
        let stopping = Some((UNLAUNCHABLE.into(), ScriptPhase::Stopping));
        assert_eq!(walking, stopping);
        let failed = ScriptPhase::Failed("couldn't spawn the script thread".into());
        assert_eq!(
            tab.read_with(cx, shown),
            Some((UNLAUNCHABLE.into(), failed))
        );
    }

    #[gpui::test]
    fn a_retreat_from_before_a_lost_connection_does_not_launch_the_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(hunt, Values::default(), false, cx)
        });
        let earlier = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        tab.update(cx, |tab, cx| {
            tab.signed_in(Status::Offline, cx);
            tab.signed_in(online_as("main"), cx);
        });
        let own = walks(&player).pop().expect("the restart retreats again");
        let _ = earlier.try_send(Ok(true));
        cx.run_until_parked();
        let early = tab.read_with(cx, |tab, _| tab.script.jobs.run().is_some());
        own.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        let launched = tab.read_with(cx, |tab, _| tab.script.jobs.run().is_some());
        end_runs(&tab, cx);
        assert!(
            !early,
            "the restart launched on the answer to a retreat from before the drop"
        );
        assert!(
            launched,
            "the restart launches once its own retreat answers"
        );
    }

    #[gpui::test]
    fn a_file_loaded_to_start_still_starts_when_the_queue_plays_before_the_run_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script(folder.join("a.ts"), Values::default(), false, cx);
            tab.load_script(folder.join("b.ts"), true, cx);
            tab.queue_script(folder.join("c.ts"), Values::default(), false, cx);
        });
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx).iter().any(|line| line == "c.ts failed")
        });
        let logged = tab.read_with(cx, logged);
        assert!(
            logged.iter().any(|line| line == "b.ts started"),
            "{logged:?}"
        );
    }

    #[gpui::test]
    fn a_script_waiting_to_restart_is_not_started_by_a_restart_request(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(Status::Offline, cx);
            let held = Some(("hunt.ts".into(), ScriptPhase::Held));
            assert_eq!(shown(tab, cx), held);
            tab.retry_script(cx);
            assert_eq!(shown(tab, cx), held);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Starting))
            );
        });
    }

    #[gpui::test]
    fn a_run_that_exits_while_a_restart_is_planned_does_not_restart(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(Status::Offline, cx);
            let exited = Outcome::Exited {
                logout: false,
                close_tab: false,
            };
            tab.script_ended(exited, cx);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Exited))
            );
        });
    }

    #[gpui::test]
    fn stopping_a_start_that_asks_for_inputs_takes_the_question_away(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, true, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(tab.script.asking_inputs(cx));
            assert!(tab.can_stop(), "a start waiting for inputs can be stopped");
            tab.stop_script(cx);
            assert!(!tab.script.asking_inputs(cx));
            assert!(!tab.can_stop());
            let loaded = Some(("hunt.ts".into(), ScriptPhase::Loaded));
            assert_eq!(shown(tab, cx), loaded, "the file is back to loaded");
            assert_eq!(logged(tab, cx), Vec::<String>::new());
        });
    }

    #[gpui::test]
    fn stop_drops_the_inputs_question_for_a_file_still_being_read(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (forever, hunt) = (folder.join("forever.ts"), folder.join("hunt.ts"));
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(forever), cx));
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == running);
        tab.update(cx, |tab, cx| {
            tab.load_script(hunt.clone(), false, cx);
            tab.stop_script(cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
        tab.update(cx, |tab, cx| {
            assert_eq!(tab.script.entry(), Some(&hunt), "hunt.ts stays loaded");
            assert!(
                !tab.script.asking_inputs(cx),
                "the question opened for a file loaded before Stop"
            );
        });
    }

    #[gpui::test]
    fn editing_inputs_while_a_start_reads_the_file_does_not_drop_the_start(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, "export default function* () {}").unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, false, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            tab.request_start(cx);
            tab.edit_inputs(cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Starting))
            );
        });
    }

    #[gpui::test]
    fn a_tab_whose_queue_waits_to_come_online_can_be_stopped(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Queued))
            );
            assert!(tab.can_stop());
            tab.stop_script(cx);
            assert_eq!(shown(tab, cx), None);
            assert!(!tab.can_stop());
            tab.signed_in(online_as("main"), cx);
            assert_eq!(shown(tab, cx), None, "a stopped queue stays stopped");
        });
    }

    #[gpui::test]
    fn a_run_the_watchdog_is_stopping_can_still_be_stopped(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, Action::Restart), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopping))
            );
            assert!(tab.can_stop());
            tab.stop_script(cx);
            assert!(!tab.can_stop());
            tab.script_ended(Outcome::Stopped, cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Stopped))
            );
        });
    }

    #[gpui::test]
    fn a_tab_waiting_to_restart_shows_that_script_not_the_next_in_its_queue(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = true);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.queue_script("farm.ts".into(), Values::default(), false, cx);
            tab.signed_in(Status::Offline, cx);
            assert_eq!(shown(tab, cx), Some(("hunt.ts".into(), ScriptPhase::Held)));
        });
    }

    #[gpui::test]
    fn script_status_follows_the_running_tab_and_clears_on_stop(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let hunt = folder.join("hunt.ts");
        std::fs::write(
            &hunt,
            r#"import { Player, Script } from "mira";
export default function* () {
  yield* Script.status("Starting");
  yield* Player.getMap();
  for (let n = 1; n <= 18; n++) yield* Script.status(String(n) + "/50 Bone Dust");
  yield* Player.getMap();
}"#,
        )
        .unwrap();
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.start_script(with_no_inputs(hunt.clone()), cx);
        });
        let next_call = || loop {
            if let Msg::Script(scripting::ToPlayer::Call(call)) =
                player.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                break call;
            }
        };
        settle(&tab, cx, |tab, _| {
            !tab.script.has_inputs() && tab.script_activity().as_deref() == Some("Starting")
        });
        let revision = tab.read_with(cx, |tab, _| tab.control_revision());
        next_call().reply.send(Ok(json!("battleunderb")));
        let _pending = next_call();
        cx.run_until_parked();
        assert_eq!(
            tab.read_with(cx, |tab, _| tab.script_activity()).as_deref(),
            Some("Starting")
        );
        cx.executor().advance_clock(Duration::from_millis(100));
        settle(&tab, cx, |tab, _| {
            tab.script_activity().as_deref() == Some("18/50 Bone Dust")
        });
        tab.update(cx, |tab, cx| {
            let shown = readers(tab, cx);
            assert_eq!(shown.dashboard["script"]["activity"], "18/50 Bone Dust");
            assert_eq!(shown.dashboard["script"]["phase"], "running");
            assert_eq!(shown.dashboard["revision"], revision);
            assert_eq!(shown.roster.as_deref(), Some("hunt.ts"));
            assert_eq!(shown.sidebar, "Running · hunt.ts · 18/50 Bone Dust");
            tab.script.jobs.ask(true);
            let waiting = crate::remote::sent(tab, cx);
            assert!(waiting["script"].get("activity").is_none());
            assert_eq!(waiting["script"]["phase"], "needsInput");
            tab.script.jobs.ask(false);
            assert_eq!(tab.script_activity().as_deref(), Some("18/50 Bone Dust"));
            tab.stop_script(cx);
            assert!(tab.script_activity().is_none());
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(hunt), cx));
        settle(&tab, cx, |tab, _| tab.watched_run().is_some());
        assert!(tab.read_with(cx, |tab, _| tab.script_activity().is_none()));
        end_runs(&tab, cx);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_watchdog_fire_is_ignored_while_a_script_dialog_waits(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            let fired = fired(tab, Action::Restart);
            tab.script.jobs.ask(true);
            assert_eq!(tab.watched_run(), None);
            tab.watchdog_fired(fired, cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::NeedsInput))
            );
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_watchdog_restart_works_on_a_tab_without_a_saved_account(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.queue_script(hunt, Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, Action::Restart), cx);
        });
        settle(&tab, cx, |tab, cx| starts(tab, cx) == 2);
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_held_script_restarts_for_its_character_after_the_tab_signs_in_with_a_saved_account(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = false);
            tab.login_captured = true;
            tab.queue_script(hunt, Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, Action::Relogin), cx);
        });
        let held = Some(("hunt.ts".into(), ScriptPhase::Held));
        settle(&tab, cx, |tab, cx| shown(tab, cx) == held);
        tab.update(cx, |tab, cx| {
            tab.signed_in(Status::Offline, cx);
            tab.sign_in(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Running))
            );
            assert_eq!(starts(tab, cx), 2);
        });
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn starting_a_loaded_file_again_asks_once_its_saved_inputs_no_longer_resolve(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            script_inputs::save(&hunt, kills(10), cx);
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt.clone(), false, cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(!tab.script.asking_inputs(cx), "the saved inputs resolve");
            script_inputs::save(&hunt, Values::new(), cx);
            tab.request_start(cx);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(tab.script.asking_inputs(cx));
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Asking))
            );
        });
    }

    #[gpui::test]
    fn answering_the_inputs_question_starts_the_script_ahead_of_a_playing_queue(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = tab(cx);
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, KILLS).unwrap();
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.load_script(hunt, true, cx);
        });
        cx.run_until_parked();
        let question = tab.update(cx, |tab, cx| {
            tab.queue_script("farm.ts".into(), Values::default(), false, cx);
            tab.script.inputs().expect("the tab asks for the inputs")
        });
        question.update(cx, |_, cx| {
            cx.emit(InputsEvent::Start(kills(5)));
            cx.emit(InputsEvent::Closed);
        });
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert_eq!(
                shown(tab, cx),
                Some(("hunt.ts".into(), ScriptPhase::Starting))
            );
        });
    }

    const QUICK: &str = "export default function* () {}\n";

    struct Readers {
        sidebar: String,
        card: (String, String, Vec<account_card::Action>),
        held: Option<String>,
        header: Option<(String, Option<String>)>,
        bar: String,
        queue: Vec<Option<String>>,
        dashboard: serde_json::Value,
        roster: Option<String>,
    }

    fn readers(tab: &RuffleView, cx: &App) -> Readers {
        let now = Instant::now();
        let presence = account_card::Presence::Open(tab.summary(cx));
        let card = account_card::card(&account("main"), &presence, false, now);
        let line = match &card.job {
            account_card::Job::Line(line) => line.text.to_string(),
            account_card::Job::Loading(_) => String::new(),
        };
        let header = scripts::status_of(tab, cx)
            .map(|status| (status.text.to_string(), status.stop.map(String::from)));
        let listed = tab.seat.viewer().get("main");
        let row = |entry: &Entry| scripts::progress(&entry.state).map(String::from);
        Readers {
            sidebar: tab.glance(now, cx).sentence().to_string(),
            card: (card.state.to_string(), line, card.actions),
            held: card.held.map(|held| held.text.to_string()),
            header,
            bar: game_bar::script_control(tab, cx).label(),
            queue: tab.script.entries().iter().map(row).collect(),
            dashboard: crate::remote::sent(tab, cx),
            roster: listed.and_then(|listed| listed.status.script),
        }
    }

    fn offers(dashboard: &serde_json::Value, action: &str) -> bool {
        dashboard["actions"]
            .as_array()
            .is_some_and(|actions| actions.contains(&json!(action)))
    }

    fn offers_stop(dashboard: &serde_json::Value) -> bool {
        offers(dashboard, "stop")
    }

    #[gpui::test]
    fn every_reader_names_the_entry_a_playing_queue_waits_on(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let (quick, kills) = (folder.join("quick.ts"), folder.join("kills.ts"));
        std::fs::write(&quick, QUICK).unwrap();
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(quick), cx));
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx)
                .iter()
                .any(|line| line.starts_with("quick.ts finished"))
        });
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills, Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Queued · kills.ts");
            assert_eq!(readers.card.0, "Queued");
            assert_eq!(readers.card.1, "kills.ts");
            assert_eq!(readers.card.2, [account_card::Action::Stop]);
            assert_eq!(
                readers.header,
                Some(("Queued kills.ts".into(), Some("kills.ts".into())))
            );
            assert_eq!(readers.bar, "Stop kills.ts");
            assert_eq!(readers.dashboard["script"]["name"], "kills.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "queued");
            assert!(offers_stop(&readers.dashboard));
        });
    }

    #[gpui::test]
    fn the_dashboard_offers_a_run_where_the_scripts_window_starts_one(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills, Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Queued · kills.ts");
            assert!(offers(&readers.dashboard, "run"), "the dashboard refuses");
            assert!(offers_stop(&readers.dashboard));
            assert_eq!(readers.bar, "Stop kills.ts");
            let manager = account_card::Presence::Open(tab.summary(cx));
            assert_eq!(manager.busy_with(), None);
            tab.start_script(with_no_inputs(forever), cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        assert_eq!(tab.read_with(cx, shown), running);
        end_runs(&tab, cx);
    }

    #[gpui::test]
    fn a_run_is_offered_exactly_when_the_status_says_one_can_start(cx: &mut gpui::TestAppContext) {
        let (tab, _, cx) = running_tab(cx);
        for phase in account_card::tests::phases() {
            for can_run in [true, false] {
                tab.update(cx, |tab, cx| {
                    tab.script.jobs.publish_as(ScriptStatus {
                        can_run,
                        can_stop: false,
                        ..ScriptStatus::showing("/s/hunt.ts", phase.clone(), None)
                    });
                    let bar = game_bar::script_control(tab, cx);
                    let start = matches!(bar, game_bar::ScriptControl::Start(Some(_)));
                    assert_eq!(start, can_run, "the game bar, {phase:?}");
                    let dashboard = crate::remote::sent(tab, cx);
                    assert_eq!(offers(&dashboard, "run"), can_run, "{phase:?}");
                });
            }
        }
    }

    #[gpui::test]
    fn every_reader_offers_stop_exactly_when_the_status_says_a_stop_does_something(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        for online in [true, false] {
            tab.update(cx, |tab, cx| {
                let status = if online {
                    online_as("main")
                } else {
                    Status::Offline
                };
                tab.signed_in(status, cx);
            });
            for phase in account_card::tests::phases() {
                for can_stop in [true, false] {
                    tab.update(cx, |tab, cx| {
                        tab.script.jobs.publish_as(ScriptStatus {
                            can_stop,
                            ..ScriptStatus::showing("/s/hunt.ts", phase.clone(), None)
                        });
                        let readers = readers(tab, cx);
                        let held = readers.held.is_some();
                        assert_eq!(held, !online && phase == ScriptPhase::Held, "{phase:?}");
                        let shows = online || held;
                        let card = readers.card.2.contains(&account_card::Action::Stop);
                        assert_eq!(card, can_stop && shows, "the card, {phase:?} {online}");
                        let bar = readers.bar.starts_with("Stop ");
                        assert_eq!(bar, can_stop, "the game bar, {phase:?}");
                        if let Some((_, stop)) = &readers.header {
                            assert_eq!(stop.is_some(), can_stop, "the header, {phase:?}");
                        }
                        let dashboard = offers_stop(&readers.dashboard);
                        assert_eq!(dashboard, can_stop, "the dashboard, {phase:?}");
                    });
                }
            }
        }
    }

    async fn live_client(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::WindowHandle<client::Client>, PathBuf) {
        cx.executor().allow_parking();
        let folder = scratch("live-client");
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs.json"), cx);
            packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
            client::init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                crate::army::Armies::new(folder.join("armies")),
                cx,
            );
            let paired = [("Phone", "https://phone.test", 0)];
            let reach = Some(crate::remote::Reach::Checking);
            crate::remote::fake(&folder, &paired, reach, None, cx);
        });
        let opening =
            cx.update(|cx| client::open(client::Home::Shared, false, Attention::Front, cx));
        (opening.await.unwrap(), folder)
    }

    fn held_tab(
        game: gpui::WindowHandle<client::Client>,
        name: &str,
        status: Status,
        cx: &mut gpui::TestAppContext,
    ) -> Entity<RuffleView> {
        let tab = game.update(cx, |client, window, cx| {
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            client.hold(tab.clone(), window, cx);
            tab
        });
        let tab = tab.unwrap();
        tab.update(cx, |tab, cx| {
            tab.adopt(&account(name), Queue::default(), cx);
            tab.signed_in(status, cx);
            tab.automation.update_scripts(|scripts| {
                scripts.safe_start_stop = false;
                scripts.restart_after_reconnect = true;
            });
        });
        tab
    }

    fn waits_for_a_launch(
        game: gpui::WindowHandle<client::Client>,
        tab: &Entity<RuffleView>,
        cx: &mut gpui::TestAppContext,
    ) -> bool {
        let account = tab.read_with(cx, |tab, _| tab.account_id()).unwrap();
        game.read_with(cx, |client, _| client.waiting(&account).is_some())
            .unwrap()
    }

    fn until(
        cx: &mut gpui::TestAppContext,
        mut done: impl FnMut(&mut gpui::TestAppContext) -> bool,
    ) {
        for _ in 0..1000 {
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the tabs never settled");
    }

    fn answered(
        mut sent: crate::remote::Sent,
        cx: &mut gpui::TestAppContext,
    ) -> Result<(), String> {
        let mut reply = None;
        until(cx, |_| {
            reply = reply.take().or_else(|| sent.reply());
            reply.is_some()
        });
        reply.unwrap()
    }

    fn blocked_list(tab: &Entity<RuffleView>, script: &Path, cx: &mut gpui::TestAppContext) {
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(script.to_owned(), Values::new());
                queue.set_values(id, None);
                queue.play();
            });
        });
    }

    fn confirm_close(window: &mut gpui::VisualTestContext) {
        window.simulate_keystrokes("tab enter");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
    }

    #[gpui::test]
    async fn closing_a_tab_stops_the_run_before_returning_home(cx: &mut gpui::TestAppContext) {
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let player = observe_retreats(&tab, cx);
        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(script.clone()), cx)
        });
        walks(&player).pop().unwrap().try_send(Ok(true)).unwrap();
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.status().live)
        });
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        window.dispatch_action(client::CloseSession);
        window.simulate_keystrokes("escape");
        assert!(tab.read_with(cx, |tab, _| tab.watched_run().is_some()));
        assert!(walks(&player).is_empty());

        window.dispatch_action(client::CloseSession);
        confirm_close(&mut window);
        assert!(tab.read_with(cx, |tab, _| tab.watched_run().is_none()));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| !tab.script.status().live)
        });
        let [home] = walks(&player).try_into().unwrap();
        assert!(tab.read_with(cx, |tab, _| tab.player_running()));
        cx.dispatch_action(game.into(), client::CloseSession);
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        assert!(walks(&player).is_empty());
        home.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        assert!(!tab.read_with(cx, |tab, _| tab.player_running()));
        assert_eq!(cx.update(|cx| client::open_tabs(cx)), 0);
        assert!(cx.windows().contains(&game.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_window_without_confirmation_retreats_in_parallel(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        let other = held_tab(game, "other", online_as("other"), cx);
        let offline = held_tab(game, "offline", Status::Offline, cx);
        let running = observe_retreats(&main, cx);
        let idle = observe_retreats(&alt, cx);
        let disconnected = observe_retreats(&offline, cx);
        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        main.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        walks(&running).pop().unwrap().try_send(Ok(true)).unwrap();
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.status().live)
        });
        cx.update(|cx| crate::settings::set_confirm_close(false, cx));
        assert!(!window.simulate_close());
        assert!(!window.simulate_close());
        until(cx, |cx| {
            main.read_with(cx, |tab, _| !tab.script.status().live)
        });
        let [first] = walks(&running).try_into().unwrap();
        let [second] = walks(&idle).try_into().unwrap();
        assert!(walks(&disconnected).is_empty());
        assert!(!other.read_with(cx, |tab, _| tab.player_running()));
        first.try_send(Ok(false)).unwrap();
        cx.run_until_parked();
        assert!(!main.read_with(cx, |tab, _| tab.player_running()));
        assert!(cx.windows().contains(&game.into()));
        assert!(
            cx.update(|cx| client::holding(&AccountId::of("alt"), cx))
                .is_none()
        );
        let home = client::Home::Shared;
        let next = cx
            .update(|cx| client::open(home, false, Attention::Background, cx))
            .await
            .unwrap();
        assert_ne!(next, game);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert!(!cx.windows().contains(&game.into()));
        assert!(second.is_closed());
        assert!(cx.windows().contains(&next.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_an_account_finishes_an_existing_walk_without_launching(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let other = held_tab(game, "alt", online_as("alt"), cx);
        let player = observe_retreats(&tab, cx);
        tab.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(folder.join("hunt.ts")), cx)
        });
        let [home] = walks(&player).try_into().unwrap();
        game.update(cx, |client, window, cx| {
            client.close_account(&AccountId::of("main"), window, cx);
            client.close_account(&AccountId::of("alt"), window, cx);
        })
        .unwrap();
        assert!(!other.read_with(cx, |tab, _| tab.player_running()));
        assert!(walks(&player).is_empty());
        home.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| client::open_tabs(cx)), 0);
        assert!(!tab.read_with(cx, |tab, _| tab.player_running()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_idle_accounts_finishes_when_the_player_cannot_return_home(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        for name in ["offline", "failed", "refused"] {
            let tab = held_tab(game, name, online_as(name), cx);
            let player = observe_retreats(&tab, cx);
            game.update(cx, |client, window, cx| {
                client.close_account(&AccountId::of(name), window, cx);
            })
            .unwrap();
            let [home] = walks(&player).try_into().unwrap();
            match name {
                "offline" => tab.update(cx, |tab, cx| tab.signed_in(Status::Offline, cx)),
                "failed" => tab.update(cx, |tab, cx| {
                    tab.player_failed("Renderer failed".into(), cx)
                }),
                _ => home.try_send(Err(BridgeError::Stopped)).unwrap(),
            }
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| client::open_tabs(cx)), 0, "{name}");
            assert!(home.is_closed());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn closing_a_window_asks_once_for_scripts_in_background_tabs(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let mut window = gpui::VisualTestContext::from_window(game.into(), cx);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        assert!(window.simulate_close());

        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        alt.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(script.clone()), cx)
        });
        until(cx, |cx| {
            alt.read_with(cx, |tab, _| tab.script.status().live)
        });
        assert!(!window.simulate_close());
        window.run_until_parked();
        window.simulate_keystrokes("escape");
        assert!(alt.read_with(cx, |tab, _| tab.script.status().live));
        cx.update(|cx| crate::settings::set_confirm_close(false, cx));
        assert!(window.simulate_close());
        cx.update(|cx| crate::settings::set_confirm_close(true, cx));

        main.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.status().live)
        });
        let idle = held_tab(game, "idle", online_as("idle"), cx);
        let player = observe_retreats(&idle, cx);
        assert!(!window.simulate_close());
        assert!(!window.simulate_close());
        window.run_until_parked();
        assert!(walks(&player).is_empty());
        confirm_close(&mut window);
        let [home] = walks(&player).try_into().unwrap();
        assert!(cx.windows().contains(&game.into()));
        drop(home);
        cx.run_until_parked();
        assert!(!cx.windows().contains(&game.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    #[ignore = "needs scripts/build-skua"]
    async fn the_dashboard_checks_a_skua_script_before_reading_its_options(
        cx: &mut gpui::TestAppContext,
    ) {
        if !in_skua_test_process() {
            return;
        }
        let (game, folder) = live_client(cx).await;
        let tab = held_tab(game, "main", online_as("main"), cx);
        let scripts = skua_scripts(&folder);
        let hunt = scripts.join("Hunt.cs");
        let reads = folder.join("reads");
        let source = format!(
            r#"public class Hunt {{
    public Hunt() {{ File.AppendAllText(@"{}", "x"); }}
    public void ScriptMain(IScriptInterface bot) {{}}
}}"#,
            reads.display()
        );
        std::fs::write(&hunt, "").unwrap();
        let sent = cx.update(|cx| {
            let sent = crate::remote::send(&tab, "run", Some(&hunt), cx);
            std::fs::write(&hunt, source).unwrap();
            sent
        });
        assert_eq!(answered(sent, cx), Err("Script".into()));
        assert!(!reads.exists());
        let sent = cx.update(|cx| crate::remote::send(&tab, "run", Some(&hunt), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        assert!(reads.exists());
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn player_failure_during_dashboard_preflight_refuses_the_run(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, FOREVER).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let sent = cx.update(|cx| {
            let sent = crate::remote::send(&tab, "run", Some(&hunt), cx);
            tab.read(cx).session.exit.fail("Renderer failed");
            sent
        });
        assert_eq!(answered(sent, cx), Err("NotNow".into()));
        tab.read_with(cx, |tab, cx| {
            assert!(crate::remote::sent(tab, cx).get("actions").is_none());
            assert!(matches!(
                tab.summary(cx).login,
                super::super::Login::Broken(_)
            ));
            assert!(tab.script.jobs.run().is_none());
            assert!(logged(tab, cx).is_empty());
        });
        let waiting = held_tab(game, "alt", Status::Offline, cx);
        waiting.update(cx, |tab, cx| {
            tab.queue_script(folder.join("farm.ts"), Values::new(), false, cx);
            assert!(tab.signed_out() && tab.can_stop());
            tab.session.exit.fail("Player stopped");
            assert!(crate::remote::sent(tab, cx).get("actions").is_none());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_run_does_what_the_scripts_windows_run_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            blocked_list(&tab, &kills, cx);
            tab
        });
        let [main, alt] = &tabs;

        main.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(forever.clone()), cx);
        });
        let sent = cx.update(|cx| crate::remote::send(alt, "run", Some(&forever), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        until(cx, |cx| {
            let runs = |tab: &Entity<RuffleView>| tab.read_with(cx, |tab, _| tab.watched_run());
            tabs.iter().all(|tab| runs(tab).is_some())
        });
        let state = |tab: &Entity<RuffleView>, cx: &mut gpui::TestAppContext| {
            tab.read_with(cx, |tab, cx| {
                let list = tab.script.status();
                (shown(tab, cx), list.playing, list.waiting)
            })
        };
        let running = Some(("forever.ts".into(), ScriptPhase::Running));
        assert_eq!(state(main, cx), (running.clone(), true, 1), "the window");
        assert_eq!(state(alt, cx), (running, true, 1), "the dashboard");

        for tab in &tabs {
            tab.update(cx, |tab, cx| tab.stop_script(cx));
        }
        until(cx, |cx| {
            let runs = |tab: &Entity<RuffleView>| {
                tab.read_with(cx, |tab, _| tab.script.jobs.run().is_some())
            };
            !tabs.iter().any(runs)
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_replace_does_what_replacing_in_the_game_window_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        let other = folder.join("other.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&other, FOREVER).unwrap();
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            blocked_list(&tab, &kills, cx);
            tab.update(cx, |tab, cx| {
                tab.start_script(with_no_inputs(forever.clone()), cx);
            });
            tab
        });
        let [main, alt] = &tabs;
        let state = |tab: &Entity<RuffleView>, cx: &mut gpui::TestAppContext| {
            tab.read_with(cx, |tab, cx| {
                let list = tab.script.status();
                (shown(tab, cx), list.playing, list.waiting)
            })
        };
        let running = |name: &str| Some((name.to_owned(), ScriptPhase::Running));
        until(cx, |cx| {
            let ready = (running("forever.ts"), true, 1);
            state(main, cx) == ready && state(alt, cx) == ready
        });

        main.update(cx, |tab, cx| tab.load_script(other.clone(), true, cx));
        let sent = cx.update(|cx| crate::remote::send(alt, "replace", Some(&other), cx));
        assert_eq!(answered(sent, cx), Ok(()));
        until(cx, |cx| state(main, cx).0 == running("other.ts"));
        until(cx, |cx| state(alt, cx).0 == running("other.ts"));
        assert_eq!(state(main, cx), (running("other.ts"), false, 1));
        assert_eq!(state(alt, cx), (running("other.ts"), false, 1));

        for tab in &tabs {
            tab.update(cx, |tab, cx| tab.stop_script(cx));
        }
        until(cx, |cx| {
            let runs = |tab: &Entity<RuffleView>| {
                tab.read_with(cx, |tab, _| tab.script.jobs.run().is_some())
            };
            !tabs.iter().any(runs)
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_dashboard_offers_each_command_exactly_when_the_status_says_it_does_something(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        for online in [true, false] {
            tab.update(cx, |tab, cx| {
                let status = if online {
                    online_as("main")
                } else {
                    Status::Offline
                };
                tab.signed_in(status, cx);
            });
            for phase in account_card::tests::phases() {
                for (can_run, can_stop) in
                    [(true, true), (true, false), (false, true), (false, false)]
                {
                    tab.update(cx, |tab, cx| {
                        tab.script.jobs.publish_as(ScriptStatus {
                            can_run,
                            can_stop,
                            ..ScriptStatus::showing("/s/hunt.ts", phase.clone(), None)
                        });
                        let dashboard = crate::remote::sent(tab, cx);
                        let offered = ["run", "replace", "stop", "login"]
                            .map(|action| offers(&dashboard, action));
                        let does_something =
                            [online && can_run, online && !can_run, can_stop, !online];
                        assert_eq!(
                            offered, does_something,
                            "{phase:?} {can_run} {can_stop} {online}"
                        );
                    });
                }
            }
        }
    }

    fn setup_for_main(n: u64, script: &Path) -> Setup {
        Setup::new(
            SetupId::numbered(n),
            format!("Setup {n}"),
            Some(script.to_owned()),
            vec![Member {
                assignment: None,
                username: "main".into(),
            }],
        )
    }

    fn main_accounts(folder: &Path) -> crate::accounts::Accounts {
        use crate::accounts::{Accounts, Draft};

        let mut accounts = Accounts::open(folder.join("accounts.json")).unwrap();
        accounts.save(None, Draft::of(&account("main"))).unwrap();
        accounts
    }

    fn start_setup(
        accounts: &crate::accounts::Accounts,
        setup: &Setup,
        start: crate::ruffle_view::SetupStart,
        cx: &mut App,
    ) {
        let result = crate::ruffle_view::start_saved_setup(
            setup,
            accounts,
            start,
            crate::ruffle_view::SetupConflicts::Ask,
            Attention::Background,
            cx,
        );
        assert!(result.is_ok());
    }

    #[gpui::test]
    async fn setup_job_player_failure_leaves_only_healthy_members_to_stop_and_finish(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let mut saved = main_accounts(&folder);
        saved
            .save(None, crate::accounts::Draft::of(&account("alt")))
            .unwrap();
        let script = folder.join("hunt.ts");
        std::fs::write(&script, FOREVER).unwrap();
        let mut setup = setup_for_main(1, &script);
        setup.add(["alt".to_owned()]);
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        cx.update(|cx| {
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (2, 0));
            alt.update(cx, |tab, cx| {
                tab.player_failed("Renderer failed".into(), cx);
                let log = tab.script_log.read(cx).page(None);
                assert_eq!(
                    log.lines.last().unwrap().text,
                    "hunt.ts stopped because the player failed"
                );
            });
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (1, 0));
            ruffle_view::stop_saved_setup(&setup, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (0, 0));
        });
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        std::fs::write(&script, QUICK).unwrap();
        cx.update(|cx| {
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (1, 0));
        });
        until(cx, |cx| {
            main.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        cx.read(|cx| {
            assert_eq!(
                ruffle_view::setup_done(&setup, cx),
                [AccountId::of("main")].into()
            );
            assert_eq!(starts(alt.read(cx), cx), 1);
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_retry_after_failure_belongs_to_the_same_setup(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("retry.ts");
        std::fs::write(&script, BROKEN).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let setup = setup_for_main(1, &script);
        cx.update(|cx| start_setup(&saved, &setup, SetupStart::Fresh, cx));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.status().can_retry)
        });
        cx.read(|cx| assert_eq!(ruffle_view::setup_at_work(&setup, cx), (0, 0)));
        std::fs::write(&script, QUICK).unwrap();
        game.update(cx, |client, _, cx| {
            client.retry_script(&AccountId::of("main"), cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (1, 0));
        })
        .unwrap();
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        cx.update(|cx| {
            assert!(ruffle_view::setup_done(&setup, cx).contains(&AccountId::of("main")));
            start_setup(&saved, &setup, SetupStart::Continue, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (0, 0));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_adopting_a_running_tab_joins_the_manual_script_once(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("manual.ts");
        std::fs::write(&script, QUICK).unwrap();
        let setup = setup_for_main(1, &script);
        let tab = game
            .update(cx, |client, window, cx| {
                let tab = cx.new(|cx| RuffleView::detached(window, cx));
                client.hold(tab.clone(), window, cx);
                tab
            })
            .unwrap();
        cx.update(|cx| {
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (0, 1));
            tab.update(cx, |tab, cx| {
                tab.automation
                    .update_scripts(|scripts| scripts.safe_start_stop = false);
                tab.start_script(with_no_inputs(script), cx);
                tab.signed_in(online_as("main"), cx);
            });
        });
        assert!(!waits_for_a_launch(game, &tab, cx));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        cx.read(|cx| {
            assert!(tab.read(cx).script.entries().is_empty());
            assert!(ruffle_view::setup_done(&setup, cx).contains(&AccountId::of("main")));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_queued_instead_of_joining_another_characters_run_keeps_saved_inputs(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, FOREVER).unwrap();
        let setup = setup_for_main(1, &script);
        let tab = held_tab(game, "alt", online_as("alt"), cx);
        tab.update(cx, |tab, cx| {
            tab.start_script(with_no_inputs(script.clone()), cx);
            tab.signed_in(Status::Offline, cx);
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        cx.update(|cx| {
            tab.update(cx, |tab, cx| {
                tab.bind_script("main", cx);
                tab.adopt(&account("main"), Queue::default(), cx);
            });
            script_inputs::save(&script, kills(5), cx);
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].values, Some(kills(5)));
            let main = AccountId::of("main");
            assert!(game.read(cx).unwrap().waiting(&main).is_some());
            ruffle_view::stop_saved_setup(&setup, cx);
            assert!(tab.read(cx).script.entries().is_empty());
            assert!(game.read(cx).unwrap().waiting(&main).is_none());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    async fn continue_saved_setup(
        saved: &crate::accounts::Accounts,
        id: SetupId,
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            ruffle_view::{SetupConflicts, SetupStart},
            schedules::{Request, SavedSetup, start_as_saved},
        };
        let request = Request {
            setup: SavedSetup::Id(id),
            start: SetupStart::Continue,
            conflicts: SetupConflicts::Ask,
            attention: Attention::Background,
            script: None,
        };
        let reached = start_as_saved(saved.path(), request, |_| true, &mut cx.to_async()).await;
        assert!(reached.ok().unwrap().await);
    }

    #[gpui::test]
    async fn setup_job_continue_keeps_completed_overrides_until_their_effective_inputs_change(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view;

        let (game, folder) = live_client(cx).await;
        let mut saved = main_accounts(&folder);
        saved
            .save(None, crate::accounts::Draft::of(&account("alt")))
            .unwrap();
        let hunt = folder.join("hunt.ts");
        let other = folder.join("failed.ts");
        let next = folder.join("next.ts");
        std::fs::write(&hunt, format!("{DEFAULT_KILLS}\n{QUICK}")).unwrap();
        std::fs::write(&other, BROKEN).unwrap();
        std::fs::write(&next, QUICK).unwrap();
        let preset = cx.update(|cx| {
            script_inputs::edit(&hunt, cx, |inputs| inputs.create("Daily", Values::new()));
            script_inputs::inputs(&hunt, cx).unwrap().selected_preset_id
        });
        let mut setup = setup_for_main(1, &other);
        setup.members[0].assignment = Some(Assignment {
            script: hunt.clone(),
            preset,
        });
        setup.add(["alt".to_owned()]);
        let id = saved.create_setup(setup.script, setup.members).unwrap();
        let main = held_tab(game, "main", online_as("main"), cx);
        let alt = held_tab(game, "alt", online_as("alt"), cx);
        let done = |saved: &crate::accounts::Accounts, cx: &App| {
            ruffle_view::setup_done(saved.setup(id).unwrap(), cx)
        };
        for step in 0..2 {
            if step == 1 {
                saved
                    .edit_setup(id, |setup| setup.set_script(Some(next.clone())))
                    .unwrap();
            }
            continue_saved_setup(&saved, id, cx).await;
            until(cx, |cx| {
                cx.read(|cx| {
                    [main.read(cx), alt.read(cx)]
                        .iter()
                        .all(|tab| tab.script.jobs.run().is_none())
                })
            });
            cx.read(|cx| {
                assert_eq!(starts(main.read(cx), cx), 1);
                assert_eq!(done(&saved, cx).len(), step + 1);
            });
        }
        for (count, expected) in [(5, 2), (6, 1), (5, 2)] {
            cx.update(|cx| {
                script_inputs::edit(&hunt, cx, |inputs| inputs.presets[0].values = kills(count))
            });
            cx.read(|cx| assert_eq!(done(&saved, cx).len(), expected));
        }
        saved
            .edit_setup(id, |setup| {
                setup.members[0].assignment.as_mut().unwrap().preset = None
            })
            .unwrap();
        cx.read(|cx| assert_eq!(done(&saved, cx), [AccountId::of("alt")].into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_changing_a_paused_preset_starts_only_the_new_values(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let mut saved = main_accounts(&folder);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, format!("{KILLS}\n{FOREVER}")).unwrap();
        let tab = held_tab(game, "main", Status::LoggedOut, cx);
        let setup = setup_for_main(1, &script);
        let id = saved.create_setup(setup.script, setup.members).unwrap();
        let [first, second] = cx.update(|cx| {
            script_inputs::edit(&script, cx, |inputs| {
                inputs.create("First", kills(1));
                inputs.create("Second", kills(2));
            });
            let presets = &script_inputs::inputs(&script, cx).unwrap().presets;
            [presets[0].id, presets[1].id]
        });
        saved
            .edit_setup(id, |setup| setup.preset = Some(first))
            .unwrap();
        continue_saved_setup(&saved, id, cx).await;
        tab.update(cx, |tab, cx| {
            tab.stop_script(cx);
            tab.signed_in(online_as("main"), cx);
            assert!(!tab.script.status().playing);
            assert_eq!(tab.script.entries()[0].values, Some(kills(1)));
        });
        saved
            .edit_setup(id, |setup| setup.preset = Some(second))
            .unwrap();
        continue_saved_setup(&saved, id, cx).await;
        cx.update(|cx| {
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries[0].values, Some(kills(2)));
            assert!(entries[0].underway());
            assert_eq!(entries.len(), 1);
            tab.update(cx, |tab, cx| tab.stop_script(cx));
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_joins_a_manual_retry_with_untouched_defaults(cx: &mut gpui::TestAppContext) {
        let (game, folder) = live_client(cx).await;
        let mut saved = main_accounts(&folder);
        let script = folder.join("hunt.ts");
        std::fs::write(&script, format!("{DEFAULT_KILLS}\n{BROKEN}")).unwrap();
        let id = saved
            .create_setup(Some(script.clone()), setup_for_main(1, &script).members)
            .unwrap();
        let setup = saved.setup(id).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        tab.update(cx, |tab, cx| tab.load_script(script.clone(), true, cx));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.status().can_retry)
        });
        std::fs::write(&script, format!("{DEFAULT_KILLS}\n{FOREVER}")).unwrap();
        tab.update(cx, |tab, cx| tab.retry_script(cx));
        let running = tab.read_with(cx, |tab, _| tab.watched_run().unwrap());
        let mut start = cx.update(|cx| crate::remote::start_fresh(id, &setup.name, cx));
        cx.run_until_parked();
        assert_eq!(start.reply(), Some(Ok(())));
        cx.read(|cx| {
            assert_eq!(tab.read(cx).watched_run(), Some(running));
            assert!(tab.read(cx).script.entries().is_empty());
        });
        tab.update(cx, |tab, cx| tab.stop_script(cx));
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_joining_a_manual_run_observes_completion_without_offering_stop(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("manual.ts");
        std::fs::write(&script, QUICK).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let setup = setup_for_main(1, &script);
        cx.update(|cx| {
            tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(script), cx));
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            assert_eq!(ruffle_view::setup_at_work(&setup, cx), (0, 0));
            assert!(tab.read(cx).script.status().can_stop);
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        cx.read(|cx| {
            assert!(ruffle_view::setup_done(&setup, cx).contains(&AccountId::of("main")));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_restarting_with_a_manual_copy_ahead_leaves_only_the_manual_copy(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("quick.ts");
        std::fs::write(&script, QUICK).unwrap();
        let tab = held_tab(game, "main", Status::LoggedOut, cx);
        let setup = setup_for_main(1, &script);
        cx.update(|cx| {
            for restart in [SetupStart::Fresh, SetupStart::Continue] {
                start_setup(&saved, &setup, SetupStart::Fresh, cx);
                let original = tab.read(cx).script.entries()[0].id;
                tab.update(cx, |tab, cx| {
                    tab.edit_queue(cx, |queue| {
                        let manual = queue.add(script.clone(), Values::new());
                        queue.move_entry(manual, original);
                    });
                });
                let manual = tab.read(cx).script.entries()[0].id;
                assert_ne!(manual, original);
                start_setup(&saved, &setup, restart, cx);
                ruffle_view::stop_saved_setup(&setup, cx);
                let entries = tab.read(cx).script.entries();
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].id, manual);
                tab.update(cx, |tab, cx| tab.edit_queue(cx, |queue| queue.clear()));
            }
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_starting_over_and_leaving_a_conflict_withdraws_the_old_queue_entry(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupConflicts, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let first = folder.join("forever.ts");
        let second = folder.join("quick.ts");
        std::fs::write(&first, FOREVER).unwrap();
        std::fs::write(&second, QUICK).unwrap();
        let tab = held_tab(game, "main", Status::LoggedOut, cx);
        let running = setup_for_main(1, &first);
        let [queued, shared] = [2, 3].map(|n| setup_for_main(n, &second));
        cx.update(|cx| {
            start_setup(&saved, &running, SetupStart::Fresh, cx);
            start_setup(&saved, &queued, SetupStart::Fresh, cx);
            start_setup(&saved, &shared, SetupStart::Fresh, cx);
            tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
            assert_eq!(ruffle_view::setup_at_work(&running, cx), (1, 0));
            for (setup, left) in [(&queued, 2), (&shared, 1)] {
                assert_eq!(ruffle_view::setup_at_work(setup, cx), (0, 1));
                let started = ruffle_view::start_saved_setup(
                    setup,
                    &saved,
                    SetupStart::Fresh,
                    SetupConflicts::Leave,
                    Attention::Background,
                    cx,
                );
                assert!(started.is_ok());
                assert_eq!(ruffle_view::setup_at_work(setup, cx), (0, 0));
                assert_eq!(ruffle_view::setup_at_work(&running, cx), (1, 0));
                assert_eq!(tab.read(cx).script.entries().len(), left);
            }
            ruffle_view::stop_saved_setup(&running, cx);
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn setup_job_stopping_after_disconnect_does_not_keep_the_login_alive(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("forever.ts");
        std::fs::write(&script, FOREVER).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let setup = setup_for_main(1, &script);
        cx.update(|cx| {
            start_setup(&saved, &setup, SetupStart::Fresh, cx);
            tab.update(cx, |tab, cx| tab.signed_in(Status::LoggedOut, cx));
            start_setup(&saved, &setup, SetupStart::Continue, cx);
            let waiting = |cx: &mut App| {
                game.update(cx, |client, _, _| {
                    client.waiting(&AccountId::of("main")).is_some()
                })
                .unwrap()
            };
            assert!(waiting(cx));
            ruffle_view::stop_saved_setup(&setup, cx);
            assert!(!waiting(cx));
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_shared_script_finishes_only_for_the_setup_that_kept_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::{self, SetupStart};

        let (game, folder) = live_client(cx).await;
        let saved = main_accounts(&folder);
        let script = folder.join("quick.ts");
        std::fs::write(&script, QUICK).unwrap();
        let tab = held_tab(game, "main", online_as("main"), cx);
        let [first, second] = [1, 2].map(|n| setup_for_main(n, &script));
        cx.update(|cx| {
            start_setup(&saved, &first, SetupStart::Fresh, cx);
            start_setup(&saved, &second, SetupStart::Fresh, cx);
            assert_eq!(ruffle_view::setup_at_work(&first, cx), (1, 0));
            assert_eq!(ruffle_view::setup_at_work(&second, cx), (1, 0));
            ruffle_view::stop_saved_setup(&first, cx);
            assert_eq!(ruffle_view::setup_at_work(&first, cx), (0, 0));
            assert_eq!(ruffle_view::setup_at_work(&second, cx), (1, 0));
        });
        until(cx, |cx| {
            tab.read_with(cx, |tab, _| tab.script.jobs.run().is_none())
        });
        assert_eq!(tab.read_with(cx, |tab, _| tab.script.entries().len()), 1);
        game.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(ruffle_view::setup_done(&first, cx).is_empty());
            assert!(ruffle_view::setup_done(&second, cx).contains(&AccountId::of("main")));
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_dashboards_stop_cancels_the_launch_the_managers_stop_cancels(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let accounts = ["first", "main", "alt"]
            .map(|name| json!({ "name": name, "username": name, "password": "hunter2" }));
        let saved = json!({ "accounts": accounts, "setups": [] });
        std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
        let tabs = ["main", "alt"].map(|name| {
            let tab = held_tab(game, name, online_as(name), cx);
            tab.update(cx, |tab, cx| {
                tab.signed_in(Status::Offline, cx);
                tab.queue_script(hunt.clone(), Values::default(), false, cx);
            });
            tab
        });
        game.update(cx, |client, window, cx| {
            client.launch(&account("first"), Attention::Background, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        game.update(cx, |client, window, cx| {
            for name in ["main", "alt"] {
                let request = JobRequest {
                    claim: None,
                    script: farm.clone(),
                    values: Values::default(),
                    replace: true,
                };
                client.run_script(&account(name), request, Attention::Background, window, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        let [main, alt] = &tabs;
        let state = |tab: &Entity<RuffleView>, cx: &mut gpui::TestAppContext| {
            let playing = tab.read_with(cx, |tab, _| tab.script.status().playing);
            (waits_for_a_launch(game, tab, cx), playing)
        };
        assert_eq!(state(main, cx), (true, true));
        assert_eq!(state(alt, cx), (true, true));

        game.update(cx, |client, _, cx| {
            client.stop_script(&AccountId::of("main"), cx)
        })
        .unwrap();
        let mut sent = cx.update(|cx| crate::remote::send(alt, "stop", None, cx));
        assert_eq!(sent.reply(), Some(Ok(())));
        assert_eq!(state(main, cx), (false, false), "the Manager's Stop");
        assert_eq!(state(alt, cx), (false, false), "the dashboard's Stop");

        let unlinked = game.update(cx, |client, window, cx| {
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            client.hold(tab.clone(), window, cx);
            tab
        });
        let unlinked = unlinked.unwrap();
        unlinked.update(cx, |tab, cx| {
            tab.queue_script(hunt, Values::default(), false, cx);
        });
        let mut sent = cx.update(|cx| crate::remote::send(&unlinked, "stop", None, cx));
        assert_eq!(sent.reply(), Some(Ok(())));
        assert!(!unlinked.read_with(cx, |tab, _| tab.script.status().playing));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn every_stop_cancels_a_signed_out_tabs_login_and_leaves_its_script_paused(
        cx: &mut gpui::TestAppContext,
    ) {
        let (game, folder) = live_client(cx).await;
        let hunt = folder.join("hunt.ts");
        let stops = ["bar", "window", "manager", "dashboard"];
        let accounts: Vec<_> = ["first", "untouched"]
            .iter()
            .chain(&stops)
            .map(|name| json!({ "name": name, "username": name, "password": "hunter2" }))
            .collect();
        let saved = json!({ "accounts": accounts, "setups": [] });
        std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
        game.update(cx, |client, window, cx| {
            client.launch(&account("first"), Attention::Background, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        let signed_out_and_asked = |name: &str, cx: &mut gpui::TestAppContext| {
            let tab = held_tab(game, name, Status::Offline, cx);
            game.update(cx, |client, window, cx| {
                let request = JobRequest {
                    claim: None,
                    script: hunt.clone(),
                    values: Values::default(),
                    replace: false,
                };
                let attention = Attention::Background;
                client.run_script(&account(name), request, attention, window, cx);
            })
            .unwrap();
            tab
        };
        let [bar, window, manager, dashboard] = stops.map(|name| signed_out_and_asked(name, cx));
        let untouched = signed_out_and_asked("untouched", cx);
        let left = |tab: &Entity<RuffleView>, cx: &mut gpui::TestAppContext| {
            let waits = waits_for_a_launch(game, tab, cx);
            tab.read_with(cx, |tab, _| {
                let listed: Vec<_> = tab.script.entries().into_iter().map(|e| e.script).collect();
                let playing = tab.script.status().playing;
                (waits, tab.signed_out(), listed, playing)
            })
        };
        let asked = (true, true, vec![hunt.clone()], true);
        for tab in [&bar, &window, &manager, &dashboard, &untouched] {
            assert_eq!(left(tab, cx), asked);
        }

        bar.update(cx, |tab, cx| tab.toggle_script(cx));
        let client = game.entity(cx).unwrap();
        cx.update(|cx| {
            let pinned = super::super::Target::Pinned(window.entity_id());
            scripts::open(client, folder.clone(), folder.clone(), pinned, cx);
        });
        cx.run_until_parked();
        let scripts = cx.update(|cx| crate::single_window::shown::<scripts::ScriptsWindow>(cx));
        let scripts = scripts.expect("the Scripts window opened");
        scripts
            .update(cx, |scripts, _, cx| scripts.stop(cx))
            .unwrap();
        cx.update(|cx| super::super::stop_accounts(&[AccountId::of("manager")], cx));
        let mut sent = cx.update(|cx| crate::remote::send(&dashboard, "stop", None, cx));
        assert_eq!(sent.reply(), Some(Ok(())));
        cx.run_until_parked();
        for _ in 0..=stops.len() {
            game.update(cx, |client, window, cx| client.take_turn(window, cx))
                .unwrap();
            cx.run_until_parked();
        }

        let stopped = (false, true, vec![hunt], false);
        assert_eq!(left(&bar, cx), stopped, "the game bar's Stop");
        assert_eq!(left(&window, cx), stopped, "the Scripts window's Stop");
        assert_eq!(left(&manager, cx), stopped, "the Manager's Stop");
        assert_eq!(left(&dashboard, cx), stopped, "the dashboard's Stop");
        let logged_in = untouched.read_with(cx, |tab, _| !tab.signed_out());
        assert!(logged_in, "a login nobody stopped takes its turn");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_manager_stops_a_queued_script_and_a_run_the_watchdog_is_restarting(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let kills = folder.join("kills.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        let stoppable = |tab: &RuffleView, cx: &App| {
            let manager = account_card::Presence::Open(tab.summary(cx));
            let found = manager.running().or_else(|| manager.queued());
            found.map(Path::to_path_buf)
        };
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills.clone(), Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let queued = readers(tab, cx).card;
            assert_eq!(queued.0, "Queued");
            assert_eq!(queued.2, [account_card::Action::Stop]);
            assert_eq!(stoppable(tab, cx), Some(kills));
            tab.stop_script(cx);
            assert_eq!(shown(tab, cx), None);
            assert_eq!(stoppable(tab, cx), None);

            tab.edit_queue(cx, Queue::clear);
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.watchdog_fired(fired(tab, Action::Restart), cx);
            let restarting = readers(tab, cx).card;
            assert_eq!(restarting.0, "Stopping");
            assert_eq!(restarting.2, [account_card::Action::Stop]);
            assert_eq!(stoppable(tab, cx), Some("hunt.ts".into()));
            tab.stop_script(cx);
            assert_eq!(readers(tab, cx).card.2, []);
            assert_eq!(stoppable(tab, cx), None);
            tab.script_ended(Outcome::Stopped, cx);
            let stopped = Some(("hunt.ts".into(), ScriptPhase::Stopped));
            assert_eq!(shown(tab, cx), stopped, "the watchdog restarted it");
        });
    }

    #[gpui::test]
    fn a_manager_run_of_a_script_that_is_stopping_starts_it_once_the_stop_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        let started = |tab: &RuffleView, cx: &App| {
            let started = |line: &&String| line.starts_with("forever.ts started");
            logged(tab, cx).iter().filter(started).count()
        };
        for (replace, runs) in [(false, 1), (true, 3)] {
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, Queue::clear);
                tab.queue_script(forever.clone(), Values::new(), false, cx);
            });
            settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
            tab.update(cx, |tab, cx| {
                assert_eq!(started(tab, cx), runs);
                tab.stop_script(cx);
                let stopping = Some(("forever.ts".into(), ScriptPhase::Stopping));
                assert_eq!(shown(tab, cx), stopping);
                let manager = account_card::Presence::Open(tab.summary(cx));
                assert_eq!(manager.busy_with(), None, "the Manager skips the tab");
                tab.queue_script(forever.clone(), Values::new(), replace, cx);
                assert_eq!(started(tab, cx), runs, "it started before the stop ended");
            });
            settle(&tab, cx, |tab, cx| {
                started(tab, cx) > runs && tab.script.jobs.run().is_some()
            });
            cx.run_until_parked();
            tab.update(cx, |tab, cx| {
                assert_eq!(started(tab, cx), runs + 1, "replace: {replace}");
                let running = Some(("forever.ts".into(), ScriptPhase::Running));
                assert_eq!(shown(tab, cx), running);
                assert_eq!(tab.script.status().waiting, 0, "a second copy waits");
                let rows: Vec<bool> = tab.script.entries().iter().map(Entry::underway).collect();
                assert_eq!(rows, [false, true], "the stopped run, then the new one");
            });
            end_runs(&tab, cx);
        }
    }

    #[gpui::test]
    fn the_manager_leaves_a_script_alone_while_the_tab_will_restart_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, _, cx) = running_tab(cx);
        let busy_with = |tab: &RuffleView, cx: &App| {
            let manager = account_card::Presence::Open(tab.summary(cx));
            manager.busy_with().map(Path::to_path_buf)
        };
        tab.update(cx, |tab, cx| {
            tab.queue_script("hunt.ts".into(), Values::default(), false, cx);
            tab.signed_in(Status::Offline, cx);
            let stopping = Some(("hunt.ts".into(), ScriptPhase::Stopping));
            assert_eq!(shown(tab, cx), stopping);
            assert_eq!(busy_with(tab, cx), Some("hunt.ts".into()));
            tab.script_ended(Outcome::Stopped, cx);
            let held = Some(("hunt.ts".into(), ScriptPhase::Held));
            assert_eq!(shown(tab, cx), held);
            assert_eq!(busy_with(tab, cx), Some("hunt.ts".into()));
            tab.stop_script(cx);
            assert_eq!(busy_with(tab, cx), None);
        });
    }

    const BROKEN: &str = "export default function* () {\n  throw new Error(\"bank is full\");\n}\n";

    #[gpui::test]
    fn a_card_offers_restart_only_after_a_failure_and_restarting_runs_the_script_again(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let (quick, broken) = (folder.join("quick.ts"), folder.join("broken.ts"));
        let (forever, kills) = (folder.join("forever.ts"), folder.join("kills.ts"));
        std::fs::write(&quick, QUICK).unwrap();
        std::fs::write(&broken, BROKEN).unwrap();
        std::fs::write(&forever, FOREVER).unwrap();
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        let logged = |tab: &RuffleView, cx: &App, event: &str| {
            let lines = logged(tab, cx);
            lines.iter().filter(|line| line.starts_with(event)).count()
        };
        let show = [account_card::Action::Show];
        tab.update(cx, |tab, cx| {
            tab.load_script(quick.clone(), false, cx);
            assert_eq!(readers(tab, cx).card.2, show);
            tab.start_script(with_no_inputs(quick), cx);
        });
        settle(&tab, cx, |tab, cx| {
            logged(tab, cx, "quick.ts finished") == 1
        });
        tab.update(cx, |tab, cx| {
            assert_eq!(readers(tab, cx).card.2, show, "a finished script");
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "quick.ts started"), 1, "it ran again");
            tab.start_script(with_no_inputs(forever), cx);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        end_runs(&tab, cx);
        tab.update(cx, |tab, cx| {
            assert_eq!(readers(tab, cx).card.2, show, "a stopped script");
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "forever.ts started"), 1, "it ran again");
            tab.start_script(with_no_inputs(broken), cx);
        });
        settle(&tab, cx, |tab, cx| logged(tab, cx, "broken.ts failed") == 1);
        tab.update(cx, |tab, cx| {
            let restart = [account_card::Action::Restart];
            assert_eq!(readers(tab, cx).card.2, restart, "a failed script");
            tab.retry_script(cx);
        });
        settle(&tab, cx, |tab, cx| logged(tab, cx, "broken.ts failed") == 2);
        tab.update(cx, |tab, cx| {
            tab.edit_queue(cx, |queue| {
                let id = queue.add(kills, Values::new());
                queue.set_values(id, None);
                queue.play();
            });
            let queued = readers(tab, cx).card;
            assert_eq!(queued.1, "kills.ts");
            assert_eq!(queued.2, [account_card::Action::Stop]);
            tab.retry_script(cx);
            assert_eq!(logged(tab, cx, "broken.ts started"), 2, "it ran again");
        });
    }

    #[gpui::test]
    fn every_reader_shows_a_run_as_stopping_until_it_ends(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(forever), cx));
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        tab.update(cx, |tab, cx| {
            tab.stop_script(cx);
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Stopping · forever.ts");
            assert_eq!(readers.card.0, "Stopping");
            assert_eq!(readers.card.2, []);
            assert_eq!(readers.header, Some(("Stopping forever.ts".into(), None)));
            assert_eq!(readers.bar, "Stopping forever.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "stopping");
            assert!(!offers_stop(&readers.dashboard));
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
    }

    #[gpui::test]
    fn the_bar_and_the_dashboard_offer_the_same_start_during_the_walk_after_a_stop(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, player, cx) = safe_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| tab.start_script(with_no_inputs(forever), cx));
        let before = walks(&player)
            .pop()
            .expect("the tab retreats before the run");
        before.try_send(Ok(true)).unwrap();
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        end_runs(&tab, cx);
        let walk = walks(&player)
            .pop()
            .expect("the tab retreats after the run");
        let can_run = tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert!(!walk.is_closed(), "the player has arrived");
            assert_eq!(readers.sidebar, "Stopping · forever.ts");
            assert_eq!(readers.card.0, "Stopping");
            assert_eq!(readers.card.2, [account_card::Action::Show]);
            assert_eq!(readers.header, Some(("Stopping forever.ts".into(), None)));
            assert_eq!(readers.dashboard["script"]["phase"], "stopping");
            let can_run = tab.script.status().can_run;
            let bar = game_bar::script_control(tab, cx);
            let start = matches!(bar, game_bar::ScriptControl::Start(Some(_)));
            assert_eq!(start, can_run, "the game bar");
            assert_eq!(offers(&readers.dashboard, "run"), can_run);
            assert!(!offers_stop(&readers.dashboard));
            can_run
        });
        assert!(can_run, "a start is refused during the walk");
    }

    #[gpui::test]
    fn the_queue_page_shows_a_list_entry_as_stopping_once_stop_is_pressed(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(forever, Values::new(), false, cx)
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        tab.update(cx, |tab, cx| {
            assert_eq!(readers(tab, cx).queue, [Some("Running".to_owned())]);
            tab.stop_script(cx);
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Stopping · forever.ts");
            assert_eq!(readers.queue, [Some("Stopping".to_owned())]);
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
    }

    #[gpui::test]
    fn every_reader_shows_a_queued_script_held_for_a_reconnect_as_waiting_to_restart(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tab, folder, cx) = running_tab(cx);
        let forever = folder.join("forever.ts");
        std::fs::write(&forever, FOREVER).unwrap();
        tab.update(cx, |tab, cx| {
            tab.queue_script(forever, Values::new(), false, cx)
        });
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_some());
        tab.update(cx, |tab, cx| tab.signed_in(Status::Offline, cx));
        settle(&tab, cx, |tab, _| tab.script.jobs.run().is_none());
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(
                readers.sidebar,
                "Disconnected · Waiting to restart forever.ts"
            );
            assert_eq!(readers.card.0, "Disconnected");
            assert_eq!(readers.card.1, "Disconnected, auto relogin is off");
            assert_eq!(
                readers.held.as_deref(),
                Some("Waiting to restart forever.ts")
            );
            assert_eq!(
                readers.card.2,
                [account_card::Action::LogIn, account_card::Action::Stop]
            );
            assert_eq!(readers.queue, [Some("Waiting to restart".to_owned())]);
            assert_eq!(
                readers.header,
                Some((
                    "forever.ts restarts after reconnecting".into(),
                    Some("forever.ts".into())
                ))
            );
            assert_eq!(readers.bar, "Stop forever.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "queued");
            assert!(offers_stop(&readers.dashboard));
            tab.stop_script(cx);
        });
    }

    #[gpui::test]
    fn a_start_that_asks_for_its_inputs_is_not_published_as_running(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let kills = folder.join("kills.ts");
        std::fs::write(&kills, format!("{KILLS}\n{QUICK}")).unwrap();
        tab.update(cx, |tab, cx| tab.load_script(kills, true, cx));
        settle(&tab, cx, |tab, cx| tab.script.asking_inputs(cx));
        tab.update(cx, |tab, cx| {
            let readers = readers(tab, cx);
            assert_eq!(readers.roster, None);
            assert_eq!(readers.sidebar, "Needs input · kills.ts");
            assert_eq!(
                readers.header,
                Some((
                    "kills.ts is waiting for you".into(),
                    Some("kills.ts".into())
                ))
            );
            assert_eq!(readers.bar, "Stop kills.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "needsInput");
        });
    }

    #[gpui::test]
    fn every_reader_names_a_file_that_is_loaded_and_not_started(cx: &mut gpui::TestAppContext) {
        let (tab, folder, cx) = running_tab(cx);
        let quick = folder.join("quick.ts");
        std::fs::write(&quick, QUICK).unwrap();
        tab.update(cx, |tab, cx| {
            tab.load_script(quick, false, cx);
            let readers = readers(tab, cx);
            assert_eq!(readers.sidebar, "Online · quick.ts");
            assert_eq!(
                readers.card,
                (
                    "Online".into(),
                    "quick.ts".into(),
                    vec![account_card::Action::Show]
                )
            );
            assert_eq!(readers.bar, "Start quick.ts");
            assert_eq!(readers.header, None);
            assert_eq!(readers.dashboard["script"]["name"], "quick.ts");
            assert_eq!(readers.dashboard["script"]["phase"], "stopped");
            assert_eq!(readers.roster, None);
        });
    }
}
