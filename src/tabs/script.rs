use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    accounts::AccountId,
    automation::watchdog::{Fired, WatchdogAction},
    bridge::BridgeError,
    packages::{self, is_skua_script},
    ruffle::{Command, Msg, Runtime},
    script_inputs::{self, Declared, Supplied},
    scripting::{Launch, Level, Limits, Outcome, Run, ScriptExecution, SkuaDiscovery, ToDialogs},
    tabs::{
        access::PendingRuns,
        inspector::{self, InputRead, StartBlocker, ready_to_run},
        jobs::{
            BatchMode, Effect, JobEvent, JobRequest, Jobs, Queue, ResolvedStep, RetreatId,
            RunEvent, ScriptPhase, ScriptStatus, Tab,
        },
        presence::TabSummaryChanged,
        queue::{QueuedJob, QueuedJobId},
        registry::{TabPlayer, TabRegistry},
        resume::RestoredWork,
        script_catalog,
        script_log::ScriptLog,
    },
};
use gpui::{App, Context, Entity, EventEmitter, SharedString, Task};

const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
pub(crate) const UNLAUNCHABLE: &str = "unlaunchable.ts";

pub(crate) struct Finished;

pub(crate) enum TabRequest {
    Select,
    ShowSingle,
    Close,
    CancelLogin,
    Return {
        account: AccountId,
        pending_jobs: Queue,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    Fill,
    Start,
    Edit,
}

#[derive(Debug, PartialEq, Eq)]
enum Preflight {
    Start,
    Ask,
}

fn preflight(read: &InputRead, saved: &Supplied) -> Preflight {
    let Ok(Declared {
        inputs: Ok(Some(definition)),
        ..
    }) = read
    else {
        return Preflight::Start;
    };
    match saved {
        Supplied::Values(values) if definition.resolve(values).is_ok() => Preflight::Start,
        Supplied::Values(_) | Supplied::StoreUnreadable => Preflight::Ask,
    }
}

#[derive(Default)]
pub(crate) struct Script {
    pub(crate) jobs: Jobs<Run>,
    queue_summary: RefCell<Option<QueueSummary>>,
    activity: Option<SharedString>,
    declares: Option<(PathBuf, bool)>,
    pub(crate) loading_options: Option<Task<()>>,
    reads: u64,
    retreat: Option<PendingRetreat>,
    close_timeout: Option<Task<()>>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct QueuedJobSummary {
    pub(crate) id: QueuedJobId,
    pub(crate) script: PathBuf,
    pub(crate) script_name: SharedString,
    pub(crate) phase: ScriptPhase,
    pub(crate) took: Option<Duration>,
}

struct QueueSummary {
    status: std::sync::Weak<ScriptStatus>,
    names: u64,
    rows: Arc<[QueuedJobSummary]>,
}

struct PendingRetreat {
    id: RetreatId,
    arrived: async_channel::Receiver<Result<bool, BridgeError>>,
    _arriving: Task<()>,
}

impl Drop for PendingRetreat {
    fn drop(&mut self) {
        self.arrived.close();
    }
}

impl Script {
    pub(crate) fn disable(&mut self, close_dialogs: impl FnOnce()) -> Option<PathBuf> {
        self.retreat = None;
        self.activity = None;
        self.forget_reads();
        close_dialogs();
        if let Some(run) = self.jobs.run() {
            run.refuse_game_calls();
            run.stop();
        }
        self.jobs.disable()
    }

    pub(crate) fn status(&self) -> &Arc<ScriptStatus> {
        self.jobs.status()
    }

    pub(crate) fn has_account_request(&self) -> bool {
        self.jobs.has_account_request()
    }

    pub(crate) fn entry(&self) -> Option<&PathBuf> {
        self.jobs.script()
    }

    pub(super) fn queue_summary(&self, cx: &App) -> Arc<[QueuedJobSummary]> {
        let mut cache = self.queue_summary.borrow_mut();
        let names = script_catalog::ScriptCatalog::names_generation(cx);
        if let Some(summary) = cache.as_ref()
            && summary.status.as_ptr() == Arc::as_ptr(self.status())
            && summary.names == names
        {
            return summary.rows.clone();
        }
        let rows: Arc<[_]> = self
            .jobs
            .summaries()
            .map(|(id, script, phase, took)| QueuedJobSummary {
                id,
                script_name: script_catalog::name(&script, cx),
                script,
                phase,
                took,
            })
            .collect();
        *cache = Some(QueueSummary {
            status: Arc::downgrade(self.status()),
            names,
            rows: rows.clone(),
        });
        rows
    }

    pub(crate) fn entries(&self) -> Vec<QueuedJob> {
        self.jobs.entries()
    }

    pub(crate) fn entry_ids(&self) -> impl Iterator<Item = QueuedJobId> {
        self.jobs.ids()
    }

    pub(crate) fn has_inputs(&self) -> bool {
        let Some(entry) = self.jobs.upcoming() else {
            return false;
        };
        match &self.declares {
            Some((read, declares)) if read == entry => *declares,
            _ => true,
        }
    }

    pub(crate) fn next_read(&mut self) -> u64 {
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

    pub(crate) fn read(&mut self, entry: &Path, declares: bool, issued: u64) -> bool {
        if !self.latest(issued) || self.jobs.upcoming().is_none_or(|path| path != entry) {
            return false;
        }
        let before = self.has_inputs();
        self.declares = Some((entry.to_path_buf(), declares));
        self.has_inputs() != before
    }
}

fn declares_inputs(read: &InputRead) -> bool {
    !matches!(
        read,
        Ok(Declared {
            inputs: Ok(None),
            ..
        })
    )
}

pub(crate) trait ScriptHost:
    Sized
    + 'static
    + EventEmitter<TabRequest>
    + EventEmitter<Finished>
    + EventEmitter<TabSummaryChanged>
{
    fn script(&self) -> &Script;
    fn script_mut(&mut self) -> &mut Script;
    fn runtime(&self) -> &Runtime;
    fn span(&self) -> &tracing::Span;
    fn script_log(&self) -> &Entity<ScriptLog>;
    fn ensure_player(&mut self, cx: &mut Context<Self>) -> bool;
    fn changed(&mut self, cx: &mut Context<Self>);
    fn tab(&self) -> Tab;
    fn login_captured(&self) -> bool;
    fn asking_inputs(&self, cx: &App) -> bool;
    fn ask_inputs(
        &mut self,
        entry: PathBuf,
        read: inspector::Inspected,
        purpose: Purpose,
        cx: &mut Context<Self>,
    );
    fn close_inputs(&mut self, cx: &mut App);
    fn dialog_queue(&self) -> &Entity<super::dialogs::DialogQueue>;
    fn start_dialogs(
        &mut self,
        entry: PathBuf,
        messages: async_channel::Receiver<ToDialogs>,
        cx: &mut Context<Self>,
    );
    fn end_dialogs(&mut self, cx: &mut App);

    fn watched_run(&self) -> Option<Instant>;

    fn closing(&self) -> bool {
        self.script().close_timeout.is_some()
    }

    fn defer_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.closing() {
            return true;
        }
        let tab = self.tab();
        if !tab.online || !tab.safe || !self.ensure_player(cx) {
            return false;
        }
        self.script_mut().close_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSE_TIMEOUT).await;
            let _ = this.update(cx, |_, cx| cx.emit(TabRequest::Close));
        }));
        self.script_mut().forget_reads();
        let effects = self.script_mut().jobs.handle(JobEvent::Close, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
        true
    }

    fn script_event(&mut self, event: JobEvent<Run>, cx: &mut Context<Self>) -> bool {
        if !self.ensure_player(cx) && !matches!(event, JobEvent::RunEnded(_)) {
            return false;
        }
        let tab = self.tab();
        let effects = self.script_mut().jobs.handle(event, &tab);
        let acted = !effects.is_empty();
        self.carry_out(effects, cx);
        if self.script().jobs.ready_to_close(&tab) {
            cx.emit(TabRequest::Close);
        }
        acted
    }

    fn carry_out(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        let mut effects = VecDeque::from(effects);
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::Check { id, script } => self.check_start(id, script, cx),
                Effect::Retreat(walk) => self.retreat(walk, cx),
                Effect::Unask => self.close_inputs(cx),
                Effect::Recall(walk) => {
                    drop(self.script_mut().retreat.take_if(|sent| sent.id == walk))
                }
                Effect::Launch(launch) => {
                    if !self.ensure_player(cx) {
                        return;
                    }
                    let run = self.launch(launch, cx);
                    let launched = JobEvent::Launched(run);
                    let tab = self.tab();
                    effects.extend(self.script_mut().jobs.handle(launched, &tab));
                }
                Effect::Stop => {
                    if let Some(run) = self.script().jobs.run() {
                        run.stop();
                    }
                }
                Effect::Refuse => {
                    if let Some(run) = self.script().jobs.run() {
                        run.refuse_game_calls();
                    }
                }
                Effect::Relog => self.runtime().relog(),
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
                        cx.emit(TabRequest::Close);
                    }
                }
                Effect::Return {
                    account,
                    pending_jobs,
                } => {
                    cx.emit(TabRequest::Return {
                        account,
                        pending_jobs,
                    });
                }
            }
        }
    }

    fn load_script(&mut self, entry: PathBuf, start: bool, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        if !self.ensure_player(cx) {
            return;
        }
        if start {
            self.supersede_pending_runs(cx);
        }
        if is_skua_script(&entry) {
            self.script_mut().forget_reads();
            self.script_mut().declares = None;
        }
        let load = JobEvent::Load {
            script: entry.clone(),
            start,
        };
        let tab = self.tab();
        let effects = self.script_mut().jobs.handle(load, &tab);
        let checks = effects
            .iter()
            .any(|effect| matches!(effect, Effect::Check { .. }));
        self.carry_out(effects, cx);
        if !checks {
            self.check_inputs(entry, Purpose::Fill, cx);
        }
        self.changed(cx);
    }

    fn edit_inputs(&mut self, cx: &mut Context<Self>) {
        if self.asking_inputs(cx) || self.script().loading_options.is_some() {
            return;
        }
        if let Some(entry) = self.script().jobs.upcoming().cloned() {
            self.check_inputs(entry, Purpose::Edit, cx);
        }
    }

    fn request_start(&mut self, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        self.begin(JobEvent::Start { again: false }, cx);
    }

    fn retry_script(&mut self, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        if self.script().status().can_retry {
            self.begin(JobEvent::Start { again: true }, cx);
        }
    }

    fn start_script(&mut self, launch: Launch, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        self.begin(JobEvent::Run(launch), cx);
    }

    fn begin(&mut self, event: JobEvent<Run>, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        if self.script_event(event, cx) {
            self.supersede_pending_runs(cx);
        }
        self.changed(cx);
    }

    fn supersede_pending_runs(&self, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        if let Some(account) = self.account_id() {
            PendingRuns::edit(cx).cancel(&account);
        }
    }

    fn check_start(&mut self, id: QueuedJobId, entry: PathBuf, cx: &mut Context<Self>) {
        self.read_inputs(
            entry,
            SkuaDiscovery::Explicit,
            cx,
            move |this, entry, read, _, cx| {
                let saved = script_inputs::saved(&entry, cx);
                let inputs = match ready_to_run(&read.0, &saved) {
                    Ok(inputs) => Some(inputs),
                    Err(StartBlocker::Inputs) => None,
                    Err(StartBlocker::Broken | StartBlocker::DotnetUnavailable) => Some(saved),
                };
                this.script_event(JobEvent::Checked { id, inputs }, cx);
                if this.script().jobs.asking(id) {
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
                if !latest || this.script().jobs.upcoming() != Some(&entry) {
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

    fn read_inputs(
        &mut self,
        entry: PathBuf,
        discovery: SkuaDiscovery,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, inspector::Inspected, bool, &mut Context<Self>) + 'static,
    ) {
        if self.runtime().exit.stopped() {
            return;
        }
        let issued = self.script_mut().next_read();
        let preview = discovery == SkuaDiscovery::Automatic && is_skua_script(&entry);
        let read =
            inspector::read_for_tab(entry.clone(), self.runtime().exit.clone(), discovery, cx);
        let task = cx.spawn(async move |this, cx| {
            let Some(read) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.ensure_player(cx) {
                    return;
                }
                let latest = this.script().latest(issued);
                let finished = latest && this.script_mut().loading_options.take().is_some();
                let declares = read.1.is_some() || declares_inputs(&read.0);
                if this.script_mut().read(&entry, declares, issued) || finished {
                    this.changed(cx);
                }
                then(this, entry, read, latest, cx)
            });
        });
        if preview {
            self.script_mut().loading_options = Some(task);
            self.changed(cx);
        } else {
            task.detach();
        }
    }

    fn retreat(&mut self, walk: RetreatId, cx: &mut Context<Self>) {
        let (moved, arrived) = async_channel::bounded(1);
        if !self.runtime().exit.stopped() {
            self.runtime().command(Command::Retreat(moved));
        }
        let span = self.span().clone();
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
                            cx.emit(TabRequest::Close);
                        }
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.script_event(JobEvent::Retreated { walk, failed }, cx);
                this.changed(cx);
            });
        });
        self.script_mut().retreat = Some(PendingRetreat {
            id: walk,
            arrived,
            _arriving: arriving,
        });
    }

    fn log_run(&self, entry: &Path, event: RunEvent, cx: &mut Context<Self>) {
        let script = script_catalog::name(entry, cx);
        self.script_log()
            .update(cx, |log, cx| log.run(script, event, cx));
    }

    fn launch(&mut self, launch: Launch, cx: &mut Context<Self>) -> Result<Run, String> {
        if self.runtime().closing() {
            return Err("The tab is closing.".into());
        }
        #[cfg(test)]
        if launch.entry.ends_with(UNLAUNCHABLE) {
            return Err("couldn't spawn the script thread".into());
        }
        let entry = launch.entry.clone();
        script_catalog::refresh_name(&entry, cx);
        let inbox = self.runtime().inbox();
        let path = entry.clone();
        let (finished, outcome) = async_channel::bounded(1);
        let (asks, asked) = async_channel::unbounded();
        let installed = packages::packages(cx).read(cx).root().to_owned();
        let sink = self.script_log().read(cx).sink();
        let started = self.span().in_scope(|| {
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
                TabRegistry::track(worker, (), None, cx);
                let updates = Self::watch_activity(&run, cx);
                self.start_dialogs(entry.clone(), asked, cx);
                let inputs = match skua_inputs {
                    Some(inputs) => Some((entry, self.script_mut().next_read(), inputs)),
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
                            if this.script_mut().read(&entry, declares, issued) {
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
                self.span().in_scope(|| {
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

    fn script_activity(&self) -> Option<SharedString> {
        self.script()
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
                    if this.script().activity == next {
                        return;
                    }
                    this.script_mut().activity = next;
                    if this.watched_run().is_some() {
                        cx.emit(TabSummaryChanged::Activity);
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

    fn script_ended(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        self.script_mut().activity = None;
        if self.runtime().closing() {
            return;
        }
        self.end_dialogs(cx);
        self.script_event(JobEvent::RunEnded(outcome), cx);
        self.changed(cx);
    }

    fn edit_queue(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue))
    where
        Self: TabPlayer,
    {
        let mut gave_work = false;
        self.apply_queue_edit(cx, |queue| {
            let (waiting, playing) = (queue.waiting_len(), queue.is_playing());
            edit(queue);
            gave_work = queue.waiting_len() > waiting || (queue.is_playing() && !playing);
        });
        if gave_work && let Some(account) = self.account_id() {
            PendingRuns::edit(cx).note_queue(&account);
        }
    }

    fn apply_queue_edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue)) {
        if !self.ensure_player(cx) {
            return;
        }
        let tab = self.tab();
        let effects = self.script_mut().jobs.edit(edit, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    #[cfg(test)]
    fn queue_script(
        &mut self,
        script: PathBuf,
        values: crate::script_inputs::Values,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_script(
            JobRequest {
                script,
                values: values.into(),
                preset: None,
                replace,
            },
            cx,
        );
    }

    fn enqueue_script(&mut self, request: JobRequest, cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        let tab = self.tab();
        let effects = self.script_mut().jobs.enqueue(request, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    fn run_batch(&mut self, mode: BatchMode, steps: &[ResolvedStep], cx: &mut Context<Self>) {
        if !self.ensure_player(cx) {
            return;
        }
        let tab = self.tab();
        let jobs = &mut self.script_mut().jobs;
        let effects = match mode {
            BatchMode::Replace => jobs.replace_batch(steps, &tab),
            BatchMode::Enqueue => jobs.enqueue_batch(steps, &tab),
        };
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    fn signing_in(&mut self, account: AccountId, pending_jobs: Queue, cx: &mut Context<Self>) {
        let tab = self.tab();
        let mut effects = self
            .script_mut()
            .jobs
            .handle(JobEvent::SigningIn(account), &tab);
        effects.extend(self.script_mut().jobs.take(pending_jobs, &tab));
        self.carry_out(effects, cx);
    }

    fn restore_jobs(&mut self, account: AccountId, work: RestoredWork, cx: &mut Context<Self>) {
        let tab = self.tab();
        let effects = self.script_mut().jobs.restore(account, work, &tab);
        self.carry_out(effects, cx);
    }

    fn stop_restored(&mut self, ids: &HashSet<QueuedJobId>, cx: &mut Context<Self>) {
        let tab = self.tab();
        let effects = self.script_mut().jobs.stop_restored(ids, &tab);
        self.carry_out(effects, cx);
        self.changed(cx);
    }

    fn stop_script(&mut self, cx: &mut Context<Self>)
    where
        Self: TabPlayer,
    {
        self.supersede_pending_runs(cx);
        self.halt_script(cx);
        cx.emit(TabRequest::CancelLogin);
    }

    fn halt_script(&mut self, cx: &mut Context<Self>) {
        self.script_mut().forget_reads();
        self.script_event(JobEvent::Stop, cx);
        self.changed(cx);
    }

    fn skip_script(&mut self, cx: &mut Context<Self>) {
        self.script_event(JobEvent::Skip, cx);
        self.changed(cx);
    }

    fn watchdog_fired(&mut self, fired: Fired, cx: &mut Context<Self>) {
        if self.watched_run() != Some(fired.run) {
            return;
        }
        let action = match fired.action {
            WatchdogAction::Relogin if !self.login_captured() => WatchdogAction::Restart,
            action => action,
        };
        self.script_event(JobEvent::Watchdog { fired, action }, cx);
        self.changed(cx);
    }

    fn bind_script(&mut self, player: &str, cx: &mut Context<Self>) {
        let published = self.script().status().clone();
        let identified = JobEvent::Identified(AccountId::of(player));
        let tab = self.tab();
        let effects = self.script_mut().jobs.handle(identified, &tab);
        if effects.is_empty() && Arc::ptr_eq(&published, self.script().status()) {
            return;
        }
        for effect in &effects {
            if let Effect::Log(entry, RunEvent::CharacterChanged) = effect {
                self.span().in_scope(|| {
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
    use super::*;
    use crate::scripting;
    use serde_json::json;

    fn read(source: &str) -> InputRead {
        script_inputs::extract("hunt.ts", Path::new("hunt.ts"), source).map_err(|error| {
            inspector::InputError::Script("This script has an error", error.into_message())
        })
    }

    #[test]
    fn only_inputs_that_cant_resolve_hold_up_a_start() {
        let declared = read(
            r#"export const inputs = {
                kills: { type: "number", label: "Kills", integer: true, min: 1, default: 5 },
                monster: { type: "string", label: "Monster", required: true },
            };"#,
        );
        let saved = |value: serde_json::Value| Supplied::Values(value.as_object().unwrap().clone());
        assert_eq!(
            preflight(&declared, &saved(json!({ "monster": "Frogzard" }))),
            Preflight::Start
        );
        assert_eq!(
            preflight(&declared, &saved(json!({}))),
            Preflight::Ask,
            "Monster has no default"
        );
        assert_eq!(
            preflight(
                &declared,
                &saved(json!({ "monster": "Frogzard", "kills": 0 }))
            ),
            Preflight::Ask
        );
        assert_eq!(
            preflight(&declared, &Supplied::StoreUnreadable),
            Preflight::Ask
        );

        assert_eq!(
            preflight(
                &read("export default function* () {}"),
                &Supplied::StoreUnreadable
            ),
            Preflight::Start
        );
        let broken: InputRead = Err(inspector::InputError::Script(
            "This script has a syntax error",
            "hunt.ts:1:1".into(),
        ));
        assert_eq!(
            preflight(&broken, &saved(json!({}))),
            Preflight::Start,
            "the run reports it"
        );
    }

    #[test]
    fn a_script_with_an_error_or_unset_inputs_is_not_ready_to_run() {
        let saved = |kills: Option<u64>| {
            let values = kills
                .map(|kills| json!({ "kills": kills }))
                .unwrap_or(json!({}));
            Supplied::Values(values.as_object().unwrap().clone())
        };
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;

        let runtime = inspector::InputError::DotnetUnavailable(scripting::RuntimeFailure::Setup(
            "Offline".into(),
        ));
        assert_eq!(
            ready_to_run(&Err(runtime), &saved(None)),
            Err(StartBlocker::DotnetUnavailable)
        );
        assert_eq!(
            ready_to_run(
                &Err(inspector::InputError::Script(
                    "This script can't be read",
                    String::new()
                )),
                &saved(None)
            ),
            Err(StartBlocker::Broken)
        );
        assert_eq!(
            ready_to_run(&read("Army.\nexport default function* () {}"), &saved(None)),
            Err(StartBlocker::Broken)
        );
        assert_eq!(
            ready_to_run(&read("export const inputs = { kills: {} };"), &saved(None)),
            Err(StartBlocker::Broken)
        );
        assert_eq!(
            ready_to_run(&read(kills), &saved(None)),
            Err(StartBlocker::Inputs)
        );
        assert_eq!(
            ready_to_run(&read(kills), &Supplied::StoreUnreadable),
            Err(StartBlocker::Inputs)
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
        let load = |script: &str| JobEvent::Load {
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
        let definition = script_inputs::extract(
            "farm.ts",
            farm,
            r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#,
        )
        .unwrap();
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
}
