use std::{
    collections::HashSet,
    mem,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::{
    queue::{QueueState, QueuedJob, QueuedJobId},
    resume::{
        AfterRun, CapturedJob, CapturedSchedule, CapturedWork, RestoredWork, SavedCurrentJob,
        SavedQueuedJob, Terminal,
    },
};
use crate::{
    accounts::AccountId,
    automation::watchdog::{Fired, WatchdogAction},
    moment::Moment,
    script_inputs::{Supplied, Values},
    scripting::{Launch, Limit, Outcome},
};

#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: QueuedJobId,
    script: PathBuf,
    inputs: JobInputs,
    preset: Option<Uuid>,
    origin: Origin,
    ahead: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    Tab,
    Account,
    Schedule,
}

#[derive(Debug, Clone, PartialEq)]
enum JobInputs {
    Listed(Option<Arc<Values>>),
    Saved,
    Given(Arc<Values>),
    StoreUnreadable,
}

impl From<Supplied> for JobInputs {
    fn from(inputs: Supplied) -> Self {
        match inputs {
            Supplied::Values(values) => Self::Given(Arc::new(values)),
            Supplied::StoreUnreadable => Self::StoreUnreadable,
        }
    }
}

impl Job {
    fn new(script: PathBuf, inputs: JobInputs) -> Self {
        Self {
            id: QueuedJobId::next(),
            script,
            inputs,
            preset: None,
            origin: Origin::Tab,
            ahead: false,
        }
    }

    fn added(script: PathBuf, values: Arc<Values>) -> Self {
        Self::new(script, JobInputs::Listed(Some(values)))
    }

    fn values(&self) -> Option<&Arc<Values>> {
        match &self.inputs {
            JobInputs::Listed(Some(values)) | JobInputs::Given(values) => Some(values),
            _ => None,
        }
    }

    fn follows_account(&self) -> bool {
        self.origin != Origin::Tab
    }

    fn listed(&self) -> bool {
        matches!(self.inputs, JobInputs::Listed(_))
    }

    fn missing_inputs(&self) -> bool {
        matches!(self.inputs, JobInputs::Listed(None))
    }

    fn supplied(&self) -> Option<Supplied> {
        match &self.inputs {
            JobInputs::StoreUnreadable => Some(Supplied::StoreUnreadable),
            _ => self
                .values()
                .map(|values| Supplied::Values((**values).clone())),
        }
    }

    fn restored(id: QueuedJobId, script: PathBuf, inputs: JobInputs) -> Self {
        Self {
            id,
            origin: Origin::Account,
            ..Self::new(script, inputs)
        }
    }

    fn saved(&self) -> Option<SavedCurrentJob> {
        Some(SavedCurrentJob {
            script: self.script.clone(),
            values: (**self.values()?).clone(),
            queued: self.listed(),
        })
    }

    fn row(&self, state: QueueState) -> QueuedJob {
        let values = match &self.inputs {
            JobInputs::Listed(values) => values.clone(),
            _ => None,
        };
        QueuedJob {
            id: self.id,
            script: self.script.clone(),
            values,
            state,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JobRequest {
    pub(crate) script: PathBuf,
    pub(crate) values: Arc<Values>,
    pub(crate) preset: Option<Uuid>,
    pub(crate) replace: bool,
}

impl From<JobRequest> for Job {
    fn from(request: JobRequest) -> Self {
        Self {
            preset: request.preset,
            origin: Origin::Account,
            ahead: request.replace,
            ..Self::added(request.script, request.values)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedStep {
    pub(crate) script: PathBuf,
    pub(crate) values: Arc<Values>,
    pub(crate) preset: Option<Uuid>,
}

impl From<&ResolvedStep> for Job {
    fn from(step: &ResolvedStep) -> Self {
        Self {
            preset: step.preset,
            origin: Origin::Account,
            ..Self::added(step.script.clone(), step.values.clone())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchMode {
    Replace,
    Enqueue,
    Interrupt,
}

#[derive(Debug, Clone, PartialEq)]
struct Schedule {
    steps: Vec<Job>,
    resume_queue: bool,
    resume: Option<Job>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Queue {
    ended: Vec<QueuedJob>,
    waiting: Vec<Job>,
    schedule: Option<Box<Schedule>>,
    playing: bool,
}

impl Queue {
    fn scheduled(&self) -> &[Job] {
        self.schedule.as_ref().map_or(&[], |s| &s.steps)
    }

    fn pending(&self) -> impl Iterator<Item = &Job> {
        self.scheduled().iter().chain(&self.waiting)
    }

    fn groups_mut(&mut self) -> impl Iterator<Item = &mut Vec<Job>> {
        self.schedule
            .iter_mut()
            .map(|s| &mut s.steps)
            .chain(std::iter::once(&mut self.waiting))
    }

    pub(super) fn has_account_request(&self) -> bool {
        self.playing && self.pending().any(Job::follows_account)
    }

    pub(crate) fn next(&self) -> Option<&Path> {
        self.pending().next().map(|job| job.script.as_path())
    }

    pub(super) fn jobs(&self) -> impl Iterator<Item = (QueuedJobId, &Path)> {
        self.pending().map(|job| (job.id, &*job.script))
    }

    pub(crate) fn requested(request: JobRequest) -> Self {
        let mut queue = Self::default();
        queue.enqueue_request(request);
        queue
    }

    pub(crate) fn of_steps(mode: BatchMode, steps: &[ResolvedStep]) -> Self {
        let mut queue = Self::default();
        queue.batch(mode, steps);
        queue
    }

    pub(super) fn capture(&self) -> CapturedWork {
        let save = |job: &Job| SavedQueuedJob {
            script: job.script.clone(),
            values: job.values().map(|values| (**values).clone()),
        };
        CapturedWork {
            current: CapturedJob::None,
            current_is_step: false,
            schedule: self.schedule.as_ref().map(|schedule| CapturedSchedule {
                playing: self.playing,
                steps: schedule.steps.iter().map(save).collect(),
            }),
            playing: self
                .schedule
                .as_ref()
                .map_or(self.playing, |s| s.resume_queue),
            waiting: self.waiting.iter().map(save).collect(),
        }
    }

    pub(super) fn waiting_len(&self) -> usize {
        self.scheduled().len() + self.waiting.len()
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playing
    }

    pub(crate) fn enqueue_request(&mut self, request: JobRequest) {
        self.enqueue(request.into());
    }

    fn enqueue(&mut self, job: Job) {
        if job.ahead {
            self.cancel_schedule();
        }
        let at = if job.ahead { 0 } else { self.waiting.len() };
        self.waiting.insert(at, job);
        self.play();
    }

    fn schedule(&mut self, jobs: impl Iterator<Item = Job>) {
        let schedule = self.schedule.get_or_insert_with(|| {
            Box::new(Schedule {
                steps: Vec::new(),
                resume_queue: self.playing,
                resume: None,
            })
        });
        schedule.steps.extend(jobs);
        self.playing = true;
    }

    fn cancel_schedule(&mut self) {
        if let Some(schedule) = self.schedule.take() {
            self.waiting.splice(..0, schedule.steps);
        }
    }

    pub(super) fn batch(&mut self, mode: BatchMode, steps: &[ResolvedStep]) {
        let jobs = steps.iter().map(Job::from);
        match mode {
            BatchMode::Interrupt => self.schedule(jobs),
            BatchMode::Replace | BatchMode::Enqueue => {
                if mode == BatchMode::Replace {
                    self.schedule = None;
                    self.waiting.clear();
                }
                self.waiting.extend(jobs);
                self.play();
            }
        }
    }

    pub(super) fn take(&mut self, pending_jobs: Queue) {
        if let Some(schedule) = pending_jobs.schedule {
            self.playing |= schedule.resume_queue;
            self.schedule(schedule.steps.into_iter());
            self.waiting.extend(pending_jobs.waiting);
            return;
        }
        if self.waiting.is_empty() {
            self.waiting = pending_jobs.waiting;
            self.playing |= pending_jobs.playing;
            return;
        }
        let (ahead, behind): (Vec<Job>, Vec<Job>) =
            pending_jobs.waiting.into_iter().partition(|job| job.ahead);
        self.waiting.splice(0..0, ahead);
        self.waiting.extend(behind);
        self.play();
    }

    fn release(&mut self) -> Queue {
        self.cancel_schedule();
        let (account_jobs, own) = mem::take(&mut self.waiting)
            .into_iter()
            .partition(Job::follows_account);
        self.waiting = own;
        Queue {
            waiting: account_jobs,
            playing: self.playing,
            ..Queue::default()
        }
    }

    pub(crate) fn add(&mut self, script: PathBuf, values: Values) -> QueuedJobId {
        let job = Job::added(script, Arc::new(values));
        let id = job.id;
        self.waiting.push(job);
        id
    }

    pub(crate) fn play(&mut self) {
        self.resume(false);
    }

    pub(super) fn resume(&mut self, active: bool) {
        if let Some(schedule) = &mut self.schedule {
            schedule.resume_queue = true;
        }
        self.playing = active || self.waiting_len() != 0;
    }

    pub(crate) fn pause(&mut self) {
        self.playing = false;
    }

    fn halt(&mut self) {
        self.cancel_schedule();
        self.pause();
    }

    pub(crate) fn set_values(&mut self, id: QueuedJobId, values: Option<Values>) {
        if let Some(job) = self.groups_mut().flatten().find(|job| job.id == id) {
            let inputs = JobInputs::Listed(values.map(Arc::new));
            if job.inputs != inputs {
                job.inputs = inputs;
                job.preset = None;
            }
        }
    }

    pub(crate) fn move_entry(&mut self, id: QueuedJobId, to: QueuedJobId) {
        for group in self.groups_mut() {
            let place = |id| group.iter().position(|job| job.id == id);
            if let (Some(from), Some(to)) = (place(id), place(to)) {
                let job = group.remove(from);
                group.insert(to, job);
                return;
            }
        }
    }

    pub(crate) fn remove(&mut self, id: QueuedJobId) {
        for group in self.groups_mut() {
            group.retain(|job| job.id != id);
        }
        self.ended.retain(|entry| entry.id != id);
    }

    pub(crate) fn clear(&mut self) {
        self.schedule = None;
        self.waiting.clear();
        self.ended.clear();
    }

    pub(crate) fn clear_finished(&mut self) {
        self.ended.clear();
    }

    fn finish(&mut self, job: &Job, outcome: &Outcome, took: Duration) {
        if job.listed() {
            self.ended.push(job.row(QueueState::Ended {
                outcome: outcome.clone(),
                took,
            }));
        }
    }

    fn take_next(&mut self) -> Option<Job> {
        if let Some(schedule) = &mut self.schedule
            && let Some(first) = schedule.steps.first()
        {
            return (self.playing && !first.missing_inputs()).then(|| Job {
                origin: Origin::Schedule,
                ..schedule.steps.remove(0)
            });
        }
        if let Some(schedule) = self.schedule.take() {
            if !self.playing {
                if let Some(mut job) = schedule.resume {
                    if let JobInputs::Given(values) = job.inputs {
                        job.inputs = JobInputs::Listed(Some(values));
                    }
                    self.waiting.insert(0, job);
                }
                return None;
            }
            self.playing = schedule.resume_queue;
            if schedule.resume.is_some() {
                return schedule.resume;
            }
        }
        if !self.playing {
            return None;
        }
        match self.waiting.first() {
            None => {
                self.playing = false;
                None
            }
            Some(job) if job.missing_inputs() => None,
            Some(_) => Some(self.waiting.remove(0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum JobState<R> {
    Disabled {
        stopping: Option<R>,
        last: Option<ScriptSummary>,
    },
    Loaded {
        script: PathBuf,
    },
    Starting {
        job: Job,
        character: Option<AccountId>,
        step: StartStep,
        since: Moment,
    },
    Running {
        job: Job,
        character: Option<AccountId>,
        run: R,
        since: Moment,
    },
    Stopping {
        job: Job,
        character: Option<AccountId>,
        run: R,
        since: Moment,
        why: StopReason,
    },
    Held {
        job: Job,
        character: AccountId,
        until: ResumeCondition,
        since: Moment,
    },
    Ended(Ending),
}

impl<R> JobState<R> {
    fn bound_job(&self) -> Option<(&Job, &AccountId)> {
        match self {
            Self::Starting { job, character, .. }
            | Self::Running { job, character, .. }
            | Self::Stopping { job, character, .. } => Some((job, character.as_ref()?)),
            Self::Held { job, character, .. } => Some((job, character)),
            Self::Disabled { .. } | Self::Loaded { .. } | Self::Ended(_) => None,
        }
    }

    fn job(&self) -> Option<&Job> {
        match self {
            JobState::Disabled { .. } | JobState::Loaded { .. } => None,
            JobState::Starting { job, .. }
            | JobState::Running { job, .. }
            | JobState::Stopping { job, .. }
            | JobState::Held { job, .. }
            | JobState::Ended(Ending { job, .. }) => Some(job),
        }
    }

    fn unstarted(job: Job, after: Option<Ending>) -> Self {
        after.map_or(JobState::Loaded { script: job.script }, JobState::Ended)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Ending {
    job: Job,
    outcome: Outcome,
    start: Moment,
    at: Moment,
}

impl Ending {
    fn shown(&self) -> ScriptSummary {
        ScriptSummary {
            entry: self.job.script.clone(),
            phase: ScriptPhase::ended(&self.outcome),
            since: Some(self.at),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum StartStep {
    Checking { after: Option<Ending> },
    Asking { after: Option<Ending> },
    Retreating { launch: Launch, walk: RetreatId },
    Launching { follows: Option<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RetreatId(u64);

#[derive(Debug, Clone, PartialEq)]
struct Leaving {
    walk: RetreatId,
    script: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
enum OnLoad {
    Idle,
    Check,
    Run(Supplied),
}

#[derive(Debug, Clone, PartialEq)]
enum StopReason {
    User,
    Skipped,
    Schedule,
    Replaced { by: PathBuf, start: OnLoad },
    Watchdog(WatchdogAction),
    ConnectionLost,
    CharacterChanged,
}

impl StopReason {
    fn update(&mut self, later: Self) {
        match (self, later) {
            (first, later @ Self::Replaced { .. }) => *first = later,
            (Self::Replaced { start, .. }, Self::User | Self::CharacterChanged) => {
                *start = OnLoad::Idle
            }
            (Self::Replaced { .. } | Self::User | Self::CharacterChanged, _) => {}
            (first, later) => *first = later,
        }
    }

    fn halts(&self) -> bool {
        matches!(
            self,
            StopReason::User
                | StopReason::CharacterChanged
                | StopReason::Replaced {
                    start: OnLoad::Idle,
                    ..
                }
        )
    }

    fn restarts(&self) -> bool {
        matches!(self, StopReason::Watchdog(_) | StopReason::ConnectionLost)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum ResumeCondition {
    Online,
    Dropped,
    Switching(Terminal),
}

#[derive(Debug)]
pub(crate) enum JobEvent<R> {
    Load {
        script: PathBuf,
        start: bool,
    },
    Start {
        again: bool,
    },
    Run(Launch),
    Replace(Launch),
    Checked {
        id: QueuedJobId,
        inputs: Option<Supplied>,
    },
    Unasked(PathBuf),
    Retreated {
        walk: RetreatId,
        failed: Option<String>,
    },
    Launched(Result<R, String>),
    RunEnded(Outcome),
    Close,
    Stop,
    Skip,
    Watchdog {
        fired: Fired,
        action: WatchdogAction,
    },
    SigningIn(AccountId),
    Identified(AccountId),
    Offline {
        lost: bool,
    },
    Online,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RunEvent {
    Started {
        place: Option<(usize, usize)>,
    },
    Ended {
        outcome: Outcome,
        took: Duration,
    },
    PlayerFailed(String),
    Interrupted,
    Scheduled,
    NotRestarted,
    CharacterChanged,
    RetreatFailed(String),
    Watchdog {
        fired: Fired,
        action: WatchdogAction,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Effect {
    Check {
        id: QueuedJobId,
        script: PathBuf,
    },
    Unask,
    Retreat(RetreatId),
    Recall(RetreatId),
    Launch(Launch),
    Stop,
    Refuse,
    Relog,
    Log(PathBuf, RunEvent),
    Ended {
        id: QueuedJobId,
        script: PathBuf,
        outcome: Outcome,
    },
    Return {
        account: AccountId,
        pending_jobs: Queue,
    },
}

pub(crate) struct Tab {
    pub(crate) now: Moment,
    pub(crate) online: bool,
    pub(crate) safe: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptPhase {
    Loaded,
    Queued,
    Held,
    Running,
    NeedsInput,
    Stopping,
    Finished,
    Stopped,
    Failed(Arc<str>),
}

impl ScriptPhase {
    pub(crate) fn ended(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Completed | Outcome::Exited { .. } => ScriptPhase::Finished,
            Outcome::Stopped => ScriptPhase::Stopped,
            Outcome::Failed { message, .. } => ScriptPhase::Failed(message.as_str().into()),
            Outcome::Killed(Limit::Turn) => {
                ScriptPhase::Failed("ran too long without waiting".into())
            }
            Outcome::Killed(Limit::Memory) => ScriptPhase::Failed("used too much memory".into()),
        }
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        match self {
            ScriptPhase::Failed(message) => Some(message),
            _ => None,
        }
    }

    pub(crate) fn unfinished(&self) -> bool {
        match self {
            ScriptPhase::Queued
            | ScriptPhase::Held
            | ScriptPhase::Running
            | ScriptPhase::NeedsInput
            | ScriptPhase::Stopping => true,
            ScriptPhase::Loaded
            | ScriptPhase::Finished
            | ScriptPhase::Stopped
            | ScriptPhase::Failed(_) => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptSummary {
    pub(crate) entry: PathBuf,
    pub(crate) phase: ScriptPhase,
    since: Option<Moment>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq)]
pub(crate) enum ScriptTime {
    Running(Moment),
    Ended(Moment),
}

impl ScriptSummary {
    pub(crate) fn new(
        entry: impl Into<PathBuf>,
        phase: ScriptPhase,
        since: Option<Moment>,
    ) -> Self {
        Self {
            entry: entry.into(),
            phase,
            since,
        }
    }

    pub(crate) fn ended_now(self) -> Self {
        Self {
            since: Some(self.since.unwrap_or_else(Moment::now)),
            ..self
        }
    }

    pub(crate) fn time(&self) -> Option<ScriptTime> {
        match self.phase {
            ScriptPhase::Running | ScriptPhase::Stopping => self.since.map(ScriptTime::Running),
            ScriptPhase::Finished | ScriptPhase::Stopped | ScriptPhase::Failed(_) => {
                self.since.map(ScriptTime::Ended)
            }
            ScriptPhase::Loaded
            | ScriptPhase::Queued
            | ScriptPhase::Held
            | ScriptPhase::NeedsInput => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptStatus {
    pub(crate) shown: Option<ScriptSummary>,
    pub(crate) effective_inputs: Option<Arc<Values>>,
    pub(crate) left: Option<ScriptSummary>,
    pub(crate) watched: Option<Instant>,
    pub(crate) waiting: usize,
    pub(crate) playing: bool,
    pub(crate) running: bool,
    pub(crate) engaged: bool,
    pub(crate) keeps: bool,
    pub(crate) live: bool,
    pub(crate) queued: Option<QueuedJobId>,
    pub(crate) can_run: bool,
    pub(crate) can_retry: bool,
    pub(crate) can_stop: bool,
    pub(crate) can_skip: bool,
    pub(crate) can_stop_queue: bool,
}

impl Default for ScriptStatus {
    fn default() -> Self {
        Self {
            shown: None,
            effective_inputs: None,
            left: None,
            watched: None,
            waiting: 0,
            playing: false,
            running: false,
            engaged: false,
            keeps: false,
            live: false,
            queued: None,
            can_run: true,
            can_retry: false,
            can_stop: false,
            can_skip: false,
            can_stop_queue: false,
        }
    }
}

#[cfg(test)]
impl ScriptStatus {
    pub(crate) fn showing(
        entry: impl Into<PathBuf>,
        phase: ScriptPhase,
        since: Option<Instant>,
    ) -> Self {
        Self::of(ScriptSummary::new(entry, phase, since.map(Moment::at)))
    }

    pub(crate) fn of(shown: ScriptSummary) -> Self {
        let phase = &shown.phase;
        let run = matches!(phase, ScriptPhase::Running | ScriptPhase::NeedsInput);
        let stopping = *phase == ScriptPhase::Stopping;
        let waits = matches!(phase, ScriptPhase::Queued | ScriptPhase::Held);
        let busy = run || stopping || *phase == ScriptPhase::Held;
        Self {
            running: run || stopping,
            engaged: run,
            keeps: run || *phase == ScriptPhase::Held,
            live: run || stopping,
            queued: (*phase == ScriptPhase::Queued).then(QueuedJobId::next),
            can_run: !busy,
            can_retry: phase.failure().is_some(),
            can_stop: run || waits,
            shown: Some(shown),
            ..Self::default()
        }
    }
}

#[cfg(test)]
impl<R> Jobs<R> {
    pub(crate) fn publish_as(&mut self, status: ScriptStatus) {
        self.status = Arc::new(status);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Jobs<R> {
    current: Option<JobState<R>>,
    queue: Queue,
    owner: Option<AccountId>,
    leaving: Option<Leaving>,
    closing: bool,
    retreats: u64,
    asked: bool,
    status: Arc<ScriptStatus>,
}

impl<R> Default for Jobs<R> {
    fn default() -> Self {
        Self {
            current: None,
            queue: Queue::default(),
            owner: None,
            leaving: None,
            closing: false,
            retreats: 0,
            asked: false,
            status: Arc::default(),
        }
    }
}

impl<R> Jobs<R> {
    pub(crate) fn disable(&mut self) -> Option<PathBuf> {
        let (stopping, stopped) = match self.current.take() {
            Some(
                JobState::Running {
                    run, job, since, ..
                }
                | JobState::Stopping {
                    run, job, since, ..
                },
            ) => (Some(run), Some((job, since.awake().elapsed()))),
            Some(JobState::Starting {
                job,
                since,
                step: StartStep::Retreating { .. } | StartStep::Launching { .. },
                ..
            }) => (None, Some((job, since.awake().elapsed()))),
            Some(JobState::Held { job, .. }) => (None, Some((job, Duration::ZERO))),
            _ => (None, None),
        };
        let stopped = stopped.map(|(job, took)| {
            self.queue.finish(&job, &Outcome::Stopped, took);
            job.script
        });
        self.queue.halt();
        self.leaving = None;
        self.current = Some(JobState::Disabled {
            stopping,
            last: self.status.left.clone(),
        });
        self.publish();
        stopped
    }

    pub(crate) fn ready_to_close(&self, tab: &Tab) -> bool {
        self.closing && (!tab.online || (self.run().is_none() && self.leaving.is_none()))
    }

    pub(crate) fn handle(&mut self, event: JobEvent<R>, tab: &Tab) -> Vec<Effect> {
        if self.closing && !matches!(event, JobEvent::RunEnded(_) | JobEvent::Retreated { .. }) {
            return Vec::new();
        }
        if let Some(JobState::Disabled { stopping, .. }) = &mut self.current {
            if matches!(event, JobEvent::RunEnded(_)) {
                *stopping = None;
            }
            return Vec::new();
        }
        let close = matches!(event, JobEvent::Close);
        let offline = matches!(event, JobEvent::Offline { .. });
        let named = matches!(event, JobEvent::Identified(_)).then_some(self.queue.playing);
        let mut walking = self.retreat();
        let mut effects = Vec::new();
        let (mut ended, mut unwalked) = (None, None);
        let mut named_a_run = false;
        match event {
            JobEvent::Load { script, start } => self.load(
                script,
                if start { OnLoad::Check } else { OnLoad::Idle },
                tab,
                &mut effects,
            ),
            JobEvent::Replace(launch) if self.asks_for(&launch.entry) => {
                effects.push(Effect::Unask);
                self.run_with(launch, tab, &mut effects);
            }
            JobEvent::Replace(launch) => {
                self.load(launch.entry, OnLoad::Run(launch.inputs), tab, &mut effects)
            }
            JobEvent::Start { again } => self.start_loaded(again, tab, &mut effects),
            JobEvent::Run(launch) => self.run_with(launch, tab, &mut effects),
            JobEvent::Checked { id, inputs } => self.checked(id, inputs, tab, &mut effects),
            JobEvent::Unasked(script) => self.unasked(&script),
            JobEvent::Retreated { walk, failed } => {
                if self.retreated(walk, failed, &mut effects) {
                    walking = None;
                }
            }
            JobEvent::Launched(run) => unwalked = self.launched(run, tab, &mut effects),
            JobEvent::RunEnded(outcome) => ended = self.run_ended(outcome, tab, &mut effects),
            JobEvent::Stop | JobEvent::Close => {
                self.closing = close;
                self.queue.halt();
                self.stop(StopReason::User, tab, &mut effects);
            }
            JobEvent::Skip => self.stop(StopReason::Skipped, tab, &mut effects),
            JobEvent::Watchdog { fired, action } => self.watchdog(fired, action, tab, &mut effects),
            JobEvent::SigningIn(account) => {
                self.change_hands(&account, &mut effects);
            }
            JobEvent::Identified(character) => {
                named_a_run = self.identified(character, tab, &mut effects);
            }
            JobEvent::Offline { lost } => self.offline(lost, tab, &mut effects),
            JobEvent::Online => {}
        }
        self.advance(ended.as_ref(), tab, &mut effects);
        let script = ended.or(unwalked);
        if (script.is_some() || close)
            && tab.safe
            && tab.online
            && !self.busy()
            && self.leaving.is_none()
        {
            let walk = walking.unwrap_or_else(|| {
                let walk = self.next_retreat();
                effects.push(Effect::Retreat(walk));
                walk
            });
            self.leaving = Some(Leaving { walk, script });
        }
        self.recall(walking, &mut effects);
        // The game names the character on every move packet. Skip publication when the run, its ownership and the queue are unchanged.
        if !effects.is_empty() || named != Some(self.queue.playing) || named_a_run {
            let fresh = self.fresh();
            if !offline || *self.status != fresh {
                self.status = Arc::new(fresh);
            }
        }
        effects
    }

    pub(crate) fn edit(&mut self, edit: impl FnOnce(&mut Queue), tab: &Tab) -> Vec<Effect> {
        if self.closing || matches!(self.current, Some(JobState::Disabled { .. })) {
            return Vec::new();
        }
        let walking = self.retreat();
        let mut effects = Vec::new();
        edit(&mut self.queue);
        self.advance(None, tab, &mut effects);
        self.recall(walking, &mut effects);
        self.publish();
        effects
    }

    pub(crate) fn ask(&mut self, asked: bool) -> bool {
        if self.asked == asked {
            return false;
        }
        self.asked = asked;
        self.publish();
        true
    }

    pub(crate) fn status(&self) -> &Arc<ScriptStatus> {
        &self.status
    }

    pub(crate) fn has_account_request(&self) -> bool {
        if self.queue.has_account_request() {
            return true;
        }
        match &self.current {
            Some(JobState::Held { job, character, .. }) => {
                self.owner.as_ref() == Some(character) && job.follows_account()
            }
            Some(current) if self.status.keeps => current.job().is_some_and(Job::follows_account),
            _ => false,
        }
    }

    pub(crate) fn take(&mut self, pending_jobs: Queue, tab: &Tab) -> Vec<Effect> {
        if pending_jobs.waiting_len() == 0 {
            return Vec::new();
        }
        self.edit(|queue| queue.take(pending_jobs), tab)
    }

    pub(crate) fn take_for_switch(&mut self, terminal: impl FnOnce(&R) -> Terminal) -> Self {
        let mut held = Self {
            owner: self.owner.clone(),
            queue: mem::take(&mut self.queue),
            ..Self::default()
        };
        if (self.status.keeps
            || matches!(
                self.current,
                Some(JobState::Stopping {
                    why: StopReason::Schedule,
                    ..
                })
            ))
            && let Some((job, character)) = self.current.as_ref().and_then(JobState::bound_job)
            && !matches!(job.inputs, JobInputs::Saved)
        {
            held.current = Some(JobState::Held {
                job: job.clone(),
                character: character.clone(),
                until: match self.run() {
                    Some(run) => ResumeCondition::Switching(terminal(run)),
                    None => ResumeCondition::Online,
                },
                since: Moment::now(),
            });
        }
        held.publish();
        held
    }

    pub(crate) fn settle_switch(&mut self) {
        let Some(JobState::Held { until, .. }) = &mut self.current else {
            return;
        };
        if let ResumeCondition::Switching(terminal) = until
            && terminal
                .get()
                .is_some_and(|end| end.outcome != Outcome::Stopped)
        {
            self.current = None;
            self.publish();
        } else {
            *until = ResumeCondition::Online;
        }
    }

    pub(crate) fn enqueue(&mut self, request: JobRequest, tab: &Tab) -> Vec<Effect> {
        let job = Job::from(request);
        let skips = job.ahead && !self.status.can_run;
        let mut effects = self.edit(|queue| queue.enqueue(job), tab);
        if skips {
            effects.extend(self.handle(JobEvent::Skip, tab));
        }
        effects
    }

    pub(crate) fn batch(
        &mut self,
        mode: BatchMode,
        steps: &[ResolvedStep],
        tab: &Tab,
    ) -> Vec<Effect> {
        if self.closing || matches!(self.current, Some(JobState::Disabled { .. })) {
            return Vec::new();
        }
        let walking = self.retreat();
        let mut effects = Vec::new();
        let interrupt = mode == BatchMode::Interrupt && self.queue.schedule.is_none();
        self.queue.batch(mode, steps);
        if mode == BatchMode::Replace {
            if let Some(JobState::Stopping { why, .. }) = &mut self.current {
                *why = StopReason::Skipped;
            }
            self.stop(StopReason::Skipped, tab, &mut effects);
        } else if interrupt && let Some(schedule) = &mut self.queue.schedule {
            match &mut self.current {
                Some(JobState::Stopping { why, .. }) => {
                    match mem::replace(why, StopReason::Skipped) {
                        StopReason::Replaced { by, start } => {
                            schedule.resume = match start {
                                OnLoad::Idle => None,
                                OnLoad::Check => Some(Job::new(by, JobInputs::Saved)),
                                OnLoad::Run(inputs) => Some(Job::new(by, inputs.into())),
                            };
                        }
                        other => *why = other,
                    }
                }
                Some(JobState::Held { .. }) => {}
                _ => self.stop(StopReason::Schedule, tab, &mut effects),
            }
        }
        self.advance(None, tab, &mut effects);
        self.recall(walking, &mut effects);
        self.publish();
        effects
    }

    pub(super) fn capture(
        &self,
        account: &AccountId,
        terminal: impl FnOnce(&R) -> Terminal,
    ) -> Option<CapturedWork> {
        if self.closing || self.owner.as_ref() != Some(account) {
            return None;
        }
        if let Some((_, character)) = self.current.as_ref().and_then(JobState::bound_job)
            && character != account
        {
            return None;
        }
        let restart_if_stopped = |job: &Job| {
            job.saved()
                .map_or(AfterRun::Leave, AfterRun::RestartIfStopped)
        };
        let current = match &self.current {
            Some(JobState::Disabled { .. }) => return None,
            None
            | Some(
                JobState::Loaded { .. }
                | JobState::Ended(_)
                | JobState::Starting {
                    step: StartStep::Checking { .. } | StartStep::Asking { .. },
                    ..
                },
            ) => CapturedJob::None,
            Some(JobState::Held {
                job,
                until: ResumeCondition::Switching(terminal),
                ..
            }) => CapturedJob::Live {
                terminal: terminal.clone(),
                then: restart_if_stopped(job),
            },
            Some(
                JobState::Starting {
                    job,
                    step: StartStep::Retreating { .. } | StartStep::Launching { .. },
                    ..
                }
                | JobState::Held { job, .. },
            ) => job.saved().map_or(CapturedJob::None, CapturedJob::Restarts),
            Some(JobState::Running { job, run, .. }) => CapturedJob::Live {
                terminal: terminal(run),
                then: job
                    .saved()
                    .map_or(AfterRun::Leave, AfterRun::RestartIfShutDown),
            },
            Some(JobState::Stopping { job, run, why, .. }) => CapturedJob::Live {
                terminal: terminal(run),
                then: match why {
                    StopReason::Watchdog(_) | StopReason::ConnectionLost => restart_if_stopped(job),
                    StopReason::Replaced {
                        by,
                        start: OnLoad::Run(Supplied::Values(values)),
                    } => AfterRun::Start(SavedCurrentJob {
                        script: by.clone(),
                        values: values.clone(),
                        queued: false,
                    }),
                    StopReason::User
                    | StopReason::Skipped
                    | StopReason::Schedule
                    | StopReason::Replaced { .. }
                    | StopReason::CharacterChanged => AfterRun::Leave,
                },
            },
        };
        Some(CapturedWork {
            current,
            current_is_step: self
                .current
                .as_ref()
                .and_then(JobState::job)
                .is_some_and(|job| job.origin == Origin::Schedule),
            ..self.queue.capture()
        })
    }

    pub(super) fn restore(
        &mut self,
        account: AccountId,
        work: RestoredWork,
        tab: &Tab,
    ) -> Vec<Effect> {
        let disabled = matches!(self.current, Some(JobState::Disabled { .. }));
        if self.closing || disabled || self.busy() || self.queue.waiting_len() != 0 {
            return Vec::new();
        }
        let walking = self.retreat();
        let mut effects = Vec::new();
        self.change_hands(&account, &mut effects);
        if let Some(current) = work.current {
            let inputs = if current.queued {
                JobInputs::Listed(Some(current.values))
            } else {
                JobInputs::Given(current.values)
            };
            self.current = Some(JobState::Held {
                job: Job::restored(current.id, current.script, inputs),
                character: account,
                until: ResumeCondition::Online,
                since: tab.now,
            });
        }
        self.queue.waiting = work
            .waiting
            .into_iter()
            .map(|row| Job::restored(row.id, row.script, JobInputs::Listed(row.values)))
            .collect();
        self.queue.playing = work.playing;
        self.advance(None, tab, &mut effects);
        self.recall(walking, &mut effects);
        self.publish();
        effects
    }

    pub(super) fn stop_restored(&mut self, ids: &HashSet<QueuedJobId>, tab: &Tab) -> Vec<Effect> {
        if self.closing {
            return Vec::new();
        }
        if let Some(schedule) = &mut self.queue.schedule {
            schedule.resume.take_if(|job| ids.contains(&job.id));
        }
        let running = match &self.current {
            Some(
                JobState::Starting { job, .. }
                | JobState::Running { job, .. }
                | JobState::Stopping {
                    job,
                    why: StopReason::Schedule,
                    ..
                }
                | JobState::Held { job, .. },
            ) => ids.contains(&job.id),
            Some(JobState::Stopping { job, why, .. }) => why.restarts() && ids.contains(&job.id),
            _ => false,
        };
        let waiting = self.queue.waiting.iter().any(|job| ids.contains(&job.id));
        if !(running || waiting) {
            return Vec::new();
        }
        let walking = self.retreat();
        let mut effects = Vec::new();
        self.queue.waiting.retain(|job| !ids.contains(&job.id));
        if self.queue.waiting_len() == 0 && (running || self.listed().is_none()) {
            self.queue.halt();
        }
        if running {
            let why = if self.queue.playing {
                StopReason::Skipped
            } else {
                StopReason::User
            };
            self.stop(why, tab, &mut effects);
        }
        self.advance(None, tab, &mut effects);
        self.recall(walking, &mut effects);
        self.publish();
        effects
    }

    fn publish(&mut self) {
        self.status = Arc::new(self.fresh());
    }

    fn fresh(&self) -> ScriptStatus {
        let at = |job: &Job, phase, since: &Moment| ScriptSummary {
            entry: job.script.clone(),
            phase,
            since: Some(*since),
        };
        let stopped = |job: &Job, since| ScriptSummary {
            entry: job.script.clone(),
            phase: ScriptPhase::Stopped,
            since,
        };
        let (current, left) = match &self.current {
            Some(JobState::Disabled { last, .. }) => {
                return ScriptStatus {
                    shown: last.clone(),
                    left: last.clone(),
                    waiting: self.queue.waiting_len(),
                    can_run: false,
                    ..ScriptStatus::default()
                };
            }
            None => (None, None),
            Some(JobState::Loaded { script }) => {
                let loaded = ScriptSummary {
                    entry: script.clone(),
                    phase: ScriptPhase::Loaded,
                    since: None,
                };
                (Some(loaded), None)
            }
            Some(JobState::Starting {
                job, step, since, ..
            }) => match step {
                StartStep::Checking { after } => (
                    Some(at(job, ScriptPhase::Running, since)),
                    after.as_ref().map(Ending::shown),
                ),
                StartStep::Asking { after } => (
                    Some(at(job, ScriptPhase::NeedsInput, since)),
                    after.as_ref().map(Ending::shown),
                ),
                StartStep::Retreating { .. } | StartStep::Launching { .. } => (
                    Some(at(job, ScriptPhase::Running, since)),
                    Some(stopped(job, None)),
                ),
            },
            Some(JobState::Running { job, since, .. }) => {
                let phase = match self.asked {
                    true => ScriptPhase::NeedsInput,
                    false => ScriptPhase::Running,
                };
                (Some(at(job, phase, since)), Some(stopped(job, None)))
            }
            Some(JobState::Stopping { job, since, .. }) => (
                Some(at(job, ScriptPhase::Stopping, since)),
                Some(stopped(job, None)),
            ),
            Some(JobState::Held { job, since, .. }) => (
                Some(at(job, ScriptPhase::Held, since)),
                Some(stopped(job, Some(*since))),
            ),
            Some(JobState::Ended(ending)) => {
                let ended = ending.shown();
                let shown = match &self.leaving {
                    Some(leaving) => ScriptSummary {
                        phase: ScriptPhase::Stopping,
                        since: leaving.script.as_ref().map(|_| ending.start),
                        ..ended.clone()
                    },
                    None => ended.clone(),
                };
                (Some(shown), Some(ended))
            }
        };
        let busy = self.busy();
        let held = matches!(self.current, Some(JobState::Held { .. }));
        let halted = matches!(&self.current, Some(JobState::Stopping { why, .. }) if why.halts());
        let next = self.queue.pending().next().filter(|_| self.queue.playing);
        let queued = next.filter(|_| !busy);
        let shown = queued.map(|job| {
            let phase = if job.missing_inputs() {
                ScriptPhase::NeedsInput
            } else {
                ScriptPhase::Queued
            };
            ScriptSummary::new(&job.script, phase, None)
        });
        let watched = match &self.current {
            Some(JobState::Running { since, .. }) if !self.asked => Some(since.awake()),
            _ => None,
        };
        let listed = self.listed().is_some();
        let failed = matches!(
            &self.current,
            Some(JobState::Ended(Ending {
                outcome: Outcome::Failed { .. } | Outcome::Killed(_),
                ..
            }))
        );
        let keeps = match &self.current {
            Some(JobState::Stopping { why, character, .. }) => {
                why.restarts() && character.is_some()
            }
            _ => busy,
        };
        let can_stop = (busy && !halted) || next.is_some();
        ScriptStatus {
            shown: shown.or(current),
            effective_inputs: match &self.current {
                Some(JobState::Held { character, .. })
                    if Some(character) != self.owner.as_ref() =>
                {
                    None
                }
                Some(current) if keeps => current.job().and_then(Job::values).cloned(),
                _ => None,
            },
            left,
            watched,
            waiting: self.queue.waiting_len(),
            playing: self.queue.playing,
            running: busy && !held,
            engaged: matches!(
                self.current,
                Some(JobState::Starting { .. } | JobState::Running { .. })
            ),
            keeps,
            live: self.run().is_some(),
            queued: queued.map(|job| job.id),
            can_run: !busy && !self.closing,
            can_retry: !self.closing && failed && next.is_none(),
            can_stop,
            can_skip: self.queue.playing && listed,
            can_stop_queue: can_stop && (self.queue.playing || listed),
        }
    }

    fn retreat(&self) -> Option<RetreatId> {
        match &self.current {
            Some(JobState::Starting {
                step: StartStep::Retreating { walk, .. },
                ..
            }) => Some(*walk),
            _ => self.leaving.as_ref().map(|leaving| leaving.walk),
        }
    }

    fn next_retreat(&mut self) -> RetreatId {
        self.retreats += 1;
        RetreatId(self.retreats)
    }

    fn recall(&self, walking: Option<RetreatId>, effects: &mut Vec<Effect>) {
        if let Some(walk) = walking
            && self.retreat() != Some(walk)
        {
            effects.insert(0, Effect::Recall(walk));
        }
    }

    fn load(&mut self, script: PathBuf, start: OnLoad, tab: &Tab, effects: &mut Vec<Effect>) {
        self.queue.halt();
        if self.run().is_some() {
            self.stop(StopReason::Replaced { by: script, start }, tab, effects);
        } else {
            self.cancel(tab, effects);
            self.open(script, start, tab, effects);
        }
    }

    fn open(&mut self, script: PathBuf, start: OnLoad, tab: &Tab, effects: &mut Vec<Effect>) {
        match start {
            OnLoad::Idle => self.current = Some(JobState::Loaded { script }),
            OnLoad::Check => {
                if self.script() != Some(&script) {
                    self.current = Some(JobState::Loaded { script });
                }
                self.start_loaded(false, tab, effects);
            }
            OnLoad::Run(inputs) => self.run_with(
                Launch {
                    entry: script,
                    inputs,
                },
                tab,
                effects,
            ),
        }
    }

    fn start_loaded(&mut self, again: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let who = self.online_as(tab);
        match self.current.take() {
            Some(JobState::Ended(Ending { mut job, .. })) if again => {
                if let JobInputs::Listed(values) = &job.inputs {
                    job.inputs = values.clone().map_or(JobInputs::Saved, JobInputs::Given);
                }
                let job = Job {
                    id: QueuedJobId::next(),
                    ..job
                };
                self.start(job, who, None, tab, effects);
            }
            Some(JobState::Ended(ending)) => {
                let job = Job::new(ending.job.script.clone(), JobInputs::Saved);
                self.check(job, who, Some(ending), tab, effects);
            }
            Some(JobState::Loaded { script }) => {
                let job = Job::new(script, JobInputs::Saved);
                self.check(job, who, None, tab, effects);
            }
            current => self.current = current,
        }
    }

    fn check(
        &mut self,
        job: Job,
        character: Option<AccountId>,
        after: Option<Ending>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        effects.push(Effect::Check {
            id: job.id,
            script: job.script.clone(),
        });
        self.current = Some(JobState::Starting {
            job,
            character,
            step: StartStep::Checking { after },
            since: tab.now,
        });
    }

    fn run_with(&mut self, launch: Launch, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(JobState::Starting {
                job,
                character,
                step: StartStep::Asking { .. },
                ..
            }) if job.script == launch.entry => {
                self.start_checked(job, character, launch.inputs, tab, effects);
            }
            None | Some(JobState::Loaded { .. } | JobState::Ended(_)) => {
                let job = Job::new(launch.entry, launch.inputs.into());
                self.start(job, self.online_as(tab), None, tab, effects);
            }
            current => self.current = current,
        }
    }

    fn online_as(&self, tab: &Tab) -> Option<AccountId> {
        self.owner.clone().filter(|_| tab.online)
    }

    fn start(
        &mut self,
        job: Job,
        character: Option<AccountId>,
        follows: Option<PathBuf>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        let Some(inputs) = job.supplied() else {
            return self.check(job, character, None, tab, effects);
        };
        let launch = Launch {
            entry: job.script.clone(),
            inputs,
        };
        let place = job.listed().then(|| {
            let at = self.queue.ended.len() + 1;
            (at, at + self.queue.waiting_len())
        });
        effects.push(Effect::Log(job.script.clone(), RunEvent::Started { place }));
        self.leaving = None;
        let step = if follows.is_none() && tab.safe {
            let walk = self.next_retreat();
            effects.push(Effect::Retreat(walk));
            StartStep::Retreating { launch, walk }
        } else {
            effects.push(Effect::Launch(launch));
            StartStep::Launching { follows }
        };
        self.current = Some(JobState::Starting {
            job,
            character,
            step,
            since: tab.now,
        });
    }

    fn checked(
        &mut self,
        id: QueuedJobId,
        inputs: Option<Supplied>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        match self.current.take() {
            Some(JobState::Starting {
                job,
                character,
                step: StartStep::Checking { after },
                since,
            }) if job.id == id => match inputs {
                Some(inputs) => {
                    self.start_checked(job, character, inputs, tab, effects);
                }
                None => {
                    self.current = Some(JobState::Starting {
                        job,
                        character,
                        step: StartStep::Asking { after },
                        since,
                    });
                }
            },
            current => self.current = current,
        }
    }

    fn start_checked(
        &mut self,
        mut job: Job,
        character: Option<AccountId>,
        inputs: Supplied,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        job.inputs = inputs.into();
        self.start(job, character, None, tab, effects);
    }

    fn asks_for(&self, script: &Path) -> bool {
        matches!(
            &self.current,
            Some(JobState::Starting {
                job,
                step: StartStep::Asking { .. },
                ..
            }) if job.script == script
        )
    }

    fn unasked(&mut self, script: &Path) {
        match self.current.take() {
            Some(JobState::Starting {
                job,
                step: StartStep::Asking { after },
                ..
            }) if job.script == script => {
                self.current = Some(JobState::unstarted(job, after));
            }
            current => self.current = current,
        }
    }

    fn retreated(
        &mut self,
        walk: RetreatId,
        failed: Option<String>,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let failure = |script: PathBuf| {
            failed.map(|error| Effect::Log(script, RunEvent::RetreatFailed(error)))
        };
        match self.current.take() {
            Some(JobState::Starting {
                job,
                character,
                step: StartStep::Retreating { launch, walk: sent },
                since,
            }) if sent == walk => {
                effects.extend(failure(job.script.clone()));
                effects.push(Effect::Launch(launch));
                self.current = Some(JobState::Starting {
                    job,
                    character,
                    step: StartStep::Launching { follows: None },
                    since,
                });
                true
            }
            current => {
                self.current = current;
                let Some(leaving) = self.leaving.take_if(|leaving| leaving.walk == walk) else {
                    return false;
                };
                effects.extend(leaving.script.and_then(failure));
                true
            }
        }
    }

    fn launched(
        &mut self,
        run: Result<R, String>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) -> Option<PathBuf> {
        match (self.current.take(), run) {
            (
                Some(JobState::Starting {
                    job,
                    character,
                    step: StartStep::Launching { .. },
                    ..
                }),
                Ok(run),
            ) => {
                self.current = Some(JobState::Running {
                    job,
                    character,
                    run,
                    since: tab.now,
                });
                None
            }
            (
                Some(JobState::Starting {
                    job,
                    step: StartStep::Launching { follows },
                    since,
                    ..
                }),
                Err(message),
            ) => {
                let outcome = Outcome::Failed {
                    message,
                    stack: None,
                };
                self.end(job, outcome, Some(since), tab, effects);
                follows
            }
            (current, _) => {
                self.current = current;
                None
            }
        }
    }

    fn run_ended(
        &mut self,
        outcome: Outcome,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) -> Option<PathBuf> {
        let (job, character, since, why) = match self.current.take() {
            Some(JobState::Running { job, since, .. }) => (job, None, since, None),
            Some(JobState::Stopping {
                job,
                character,
                since,
                why,
                ..
            }) => (job, character, since, Some(why)),
            current => {
                self.current = current;
                return None;
            }
        };
        let left = matches!(outcome, Outcome::Exited { logout, close_tab } if logout || close_tab);
        let ran = (!left).then(|| job.script.clone());
        let stopped = outcome == Outcome::Stopped;
        match (why, character) {
            (Some(StopReason::Schedule), owner)
                if stopped
                    && owner == self.owner
                    && let Some(schedule) = &mut self.queue.schedule =>
            {
                effects.push(Effect::Log(job.script.clone(), RunEvent::Scheduled));
                schedule.resume = Some(job);
            }
            (Some(StopReason::Watchdog(action)), Some(character)) if stopped => {
                let until = match action {
                    WatchdogAction::Restart => ResumeCondition::Online,
                    WatchdogAction::Relogin => {
                        effects.push(Effect::Relog);
                        ResumeCondition::Dropped
                    }
                };
                self.current = Some(JobState::Held {
                    job,
                    character,
                    until,
                    since: tab.now,
                });
            }
            (Some(StopReason::ConnectionLost), Some(character)) if stopped => {
                effects.push(Effect::Log(job.script.clone(), RunEvent::Interrupted));
                self.current = Some(JobState::Held {
                    job,
                    character,
                    until: ResumeCondition::Online,
                    since: tab.now,
                });
            }
            (Some(StopReason::Replaced { by, start }), _) => {
                self.end(job, outcome, Some(since), tab, effects);
                self.open(by, start, tab, effects);
            }
            _ => self.end(job, outcome, Some(since), tab, effects),
        }
        ran
    }

    fn stop(&mut self, why: StopReason, tab: &Tab, effects: &mut Vec<Effect>) {
        if let Some(JobState::Stopping { why: first, .. }) = &mut self.current {
            first.update(why);
            return;
        }
        match self.current.take() {
            Some(JobState::Starting {
                job,
                character,
                step: StartStep::Retreating { .. },
                ..
            }) if matches!(why, StopReason::Schedule)
                && character == self.owner
                && let Some(schedule) = &mut self.queue.schedule =>
            {
                schedule.resume = Some(job);
            }
            Some(JobState::Running {
                job,
                character,
                run,
                since,
            }) => {
                effects.push(Effect::Stop);
                self.current = Some(JobState::Stopping {
                    job,
                    character,
                    run,
                    since,
                    why,
                });
            }
            current => {
                self.current = current;
                self.cancel(tab, effects);
            }
        }
    }

    fn cancel(&mut self, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(JobState::Starting {
                job, step, since, ..
            }) => match step {
                StartStep::Checking { after } => {
                    self.current = Some(JobState::unstarted(job, after))
                }
                StartStep::Asking { after } => {
                    effects.push(Effect::Unask);
                    self.current = Some(JobState::unstarted(job, after));
                }
                StartStep::Retreating { .. } | StartStep::Launching { .. } => {
                    self.end(job, Outcome::Stopped, Some(since), tab, effects);
                }
            },
            Some(JobState::Held { job, .. }) => {
                self.end(job, Outcome::Stopped, Some(tab.now), tab, effects);
            }
            current => self.current = current,
        }
    }

    fn end(
        &mut self,
        job: Job,
        outcome: Outcome,
        start: Option<Moment>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        let took = start.map(|at| tab.now.awake().saturating_duration_since(at.awake()));
        if let Some(took) = took {
            let ended = RunEvent::Ended {
                outcome: outcome.clone(),
                took,
            };
            effects.push(Effect::Log(job.script.clone(), ended));
        }
        effects.push(Effect::Ended {
            id: job.id,
            script: job.script.clone(),
            outcome: outcome.clone(),
        });
        let took = took.unwrap_or_default();
        self.queue.finish(&job, &outcome, took);
        if let Outcome::Exited { logout, close_tab } = outcome
            && (logout || close_tab)
        {
            self.queue.halt();
        }
        self.current = Some(JobState::Ended(Ending {
            job,
            outcome,
            start: start.unwrap_or(tab.now),
            at: tab.now,
        }));
    }

    fn watchdog(
        &mut self,
        fired: Fired,
        action: WatchdogAction,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        if !tab.online {
            return;
        }
        match self.current.take() {
            Some(JobState::Running {
                job,
                character,
                run,
                since,
            }) if since.awake() == fired.run => {
                let watchdog = RunEvent::Watchdog { fired, action };
                effects.push(Effect::Log(job.script.clone(), watchdog));
                effects.push(Effect::Stop);
                self.current = Some(JobState::Stopping {
                    job,
                    character: character.or_else(|| self.owner.clone()),
                    run,
                    since,
                    why: StopReason::Watchdog(action),
                });
            }
            current => self.current = current,
        }
    }

    fn change_hands(&mut self, to: &AccountId, effects: &mut Vec<Effect>) -> bool {
        if self.owner.as_ref() == Some(to) {
            return false;
        }
        let Some(from) = self.owner.replace(to.clone()) else {
            return false;
        };
        let pending_jobs = self.queue.release();
        if pending_jobs.next().is_some() {
            effects.push(Effect::Return {
                account: from,
                pending_jobs,
            });
        }
        true
    }

    fn identified(&mut self, who: AccountId, tab: &Tab, effects: &mut Vec<Effect>) -> bool {
        let changed = self.change_hands(&who, effects);
        if changed {
            self.queue.halt();
        }
        let Some(
            JobState::Starting { job, character, .. }
            | JobState::Running { job, character, .. }
            | JobState::Stopping { job, character, .. },
        ) = &mut self.current
        else {
            return changed && matches!(self.current, Some(JobState::Held { .. }));
        };
        let unnamed = character.is_none();
        if *character.get_or_insert_with(|| who.clone()) == who {
            return unnamed;
        }
        effects.push(Effect::Log(job.script.clone(), RunEvent::CharacterChanged));
        if self.run().is_some() {
            effects.push(Effect::Refuse);
        }
        self.queue.halt();
        self.stop(StopReason::CharacterChanged, tab, effects);
        false
    }

    fn offline(&mut self, lost: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        if let Some(JobState::Held { until, .. }) = &mut self.current {
            *until = ResumeCondition::Online;
            return;
        }
        let Some(owner) = self.owner.as_ref().filter(|_| lost) else {
            return;
        };
        match self.current.take() {
            Some(JobState::Running {
                job,
                character,
                run,
                since,
            }) => {
                effects.push(Effect::Stop);
                self.current = Some(JobState::Stopping {
                    job,
                    character: Some(character.unwrap_or_else(|| owner.clone())),
                    run,
                    since,
                    why: StopReason::ConnectionLost,
                });
            }
            Some(JobState::Starting {
                job,
                character,
                step: StartStep::Retreating { .. },
                ..
            }) => {
                effects.push(Effect::Log(job.script.clone(), RunEvent::Interrupted));
                self.current = Some(JobState::Held {
                    job,
                    character: character.unwrap_or_else(|| owner.clone()),
                    until: ResumeCondition::Online,
                    since: tab.now,
                });
            }
            current => self.current = current,
        }
    }

    fn advance(&mut self, ran: Option<&PathBuf>, tab: &Tab, effects: &mut Vec<Effect>) {
        let Some(who) = self.online_as(tab) else {
            if !self.busy() && self.queue.waiting_len() == 0 && self.queue.schedule.is_none() {
                self.queue.halt();
            }
            return;
        };
        if let Some(JobState::Held {
            until: ResumeCondition::Online,
            ..
        }) = &self.current
            && let Some(JobState::Held { job, character, .. }) = self.current.take()
        {
            if character != who {
                effects.push(Effect::Log(job.script.clone(), RunEvent::NotRestarted));
                if let Some(schedule) = &mut self.queue.schedule {
                    schedule.resume_queue = false;
                } else {
                    self.queue.halt();
                }
                self.end(job, Outcome::Stopped, None, tab, effects);
            } else if job.origin != Origin::Schedule
                && let Some(schedule) = &mut self.queue.schedule
            {
                schedule.resume = Some(job);
            } else {
                self.start(job, Some(character), None, tab, effects);
            }
        }
        if !self.busy()
            && let Some(job) = self.queue.take_next()
        {
            self.start(job, Some(who), ran.cloned(), tab, effects);
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.current,
            Some(
                JobState::Starting { .. }
                    | JobState::Running { .. }
                    | JobState::Stopping { .. }
                    | JobState::Held { .. }
            )
        )
    }

    pub(crate) fn run(&self) -> Option<&R> {
        match &self.current {
            Some(JobState::Running { run, .. } | JobState::Stopping { run, .. }) => Some(run),
            _ => None,
        }
    }

    pub(crate) fn script(&self) -> Option<&PathBuf> {
        match self.current.as_ref()? {
            JobState::Loaded { script } => Some(script),
            current => current.job().map(|job| &job.script),
        }
    }

    pub(crate) fn preset(&self) -> Option<Uuid> {
        self.current.as_ref()?.job()?.preset
    }

    pub(crate) fn upcoming(&self) -> Option<&PathBuf> {
        match &self.current {
            Some(JobState::Stopping {
                why: StopReason::Replaced { by, .. },
                ..
            }) => Some(by),
            _ => self.script(),
        }
    }

    pub(crate) fn input_job(&self) -> Option<QueuedJobId> {
        if self.status.shown.as_ref()?.phase != ScriptPhase::NeedsInput {
            return None;
        }
        match &self.current {
            Some(JobState::Starting { job, .. }) => Some(job.id),
            _ => self.status.queued,
        }
    }

    pub(crate) fn entries(&self) -> Vec<QueuedJob> {
        let live = self.live_jobs().map(|(job, phase)| {
            job.row(
                phase
                    .cloned()
                    .map_or(QueueState::Waiting, QueueState::Underway),
            )
        });
        self.queue.ended.iter().cloned().chain(live).collect()
    }

    pub(super) fn summaries(
        &self,
    ) -> impl Iterator<Item = (QueuedJobId, PathBuf, ScriptPhase, Option<Duration>)> {
        let ended = self.queue.ended.iter().map(|job| {
            let QueueState::Ended { outcome, took } = &job.state else {
                unreachable!()
            };
            (
                job.id,
                job.script.clone(),
                ScriptPhase::ended(outcome),
                Some(*took),
            )
        });
        ended.chain(self.live_jobs().map(|(job, phase)| {
            (
                job.id,
                job.script.clone(),
                phase.cloned().unwrap_or(ScriptPhase::Queued),
                None,
            )
        }))
    }

    fn live_jobs(&self) -> impl Iterator<Item = (&Job, Option<&ScriptPhase>)> {
        let underway = self
            .listed()
            .zip(self.status.shown.as_ref())
            .map(|(job, shown)| (job, Some(&shown.phase)));
        let waiting = self.queue.pending().map(|job| (job, None));
        underway.into_iter().chain(waiting)
    }

    pub(crate) fn movable_target(&self, id: QueuedJobId, index: usize) -> Option<QueuedJobId> {
        let pinned = self.queue.ended.len() + usize::from(self.listed().is_some());
        let scheduled = self.queue.scheduled();
        let index = index.checked_sub(pinned)?;
        let (group, at) = if index < scheduled.len() {
            (scheduled, index)
        } else {
            (self.queue.waiting.as_slice(), index - scheduled.len())
        };
        let target = group.get(at)?;
        group.iter().any(|job| job.id == id).then_some(target.id)
    }

    pub(crate) fn removable(&self, id: QueuedJobId) -> bool {
        self.queue.pending().any(|job| job.id == id)
            || self.queue.ended.iter().any(|job| job.id == id)
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = QueuedJobId> {
        let ended = self.queue.ended.iter().map(|entry| entry.id);
        let running = self.listed().map(|job| job.id);
        let waiting = self.queue.pending().map(|job| job.id);
        ended.chain(running).chain(waiting)
    }

    pub(super) fn has_active_row(&self) -> bool {
        self.listed().is_some()
    }

    pub(super) fn has_any(&self, ids: &HashSet<QueuedJobId>) -> bool {
        let current = self.current.as_ref().and_then(JobState::job);
        let resume = self.queue.schedule.as_ref().and_then(|s| s.resume.as_ref());
        let mut jobs = current
            .into_iter()
            .chain(resume)
            .chain(self.queue.pending());
        jobs.any(|job| ids.contains(&job.id))
    }

    fn listed(&self) -> Option<&Job> {
        let job = self.current.as_ref()?.job()?;
        (self.busy() && job.listed()).then_some(job)
    }
}

#[cfg(test)]
mod tests;
