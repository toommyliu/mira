use std::{
    mem,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    queue::{QueueState, QueuedJob, QueuedJobId},
    requests::{JobClaim, MemberProgress},
};
use crate::{
    accounts::AccountId,
    automation::watchdog::{Fired, WatchdogAction},
    script_inputs::{Supplied, Values},
    scripting::{Launch, Limit, Outcome},
};

#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: QueuedJobId,
    latest: QueuedJobId,
    script: PathBuf,
    inputs: JobInputs,
    origin: Origin,
    claims: Vec<Rc<JobClaim>>,
    ahead: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    Tab,
    Account,
    Setup,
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
        let id = QueuedJobId::next();
        Self {
            id,
            latest: id,
            script,
            inputs,
            origin: Origin::Tab,
            claims: Vec::new(),
            ahead: false,
        }
    }

    fn added(script: PathBuf, values: Arc<Values>) -> Self {
        Self::new(script, JobInputs::Listed(Some(values)))
    }

    fn publish(&self, progress: MemberProgress) {
        let progress = match (self.origin, progress) {
            (
                Origin::Tab | Origin::Account,
                MemberProgress::Waiting(_) | MemberProgress::Running(_) | MemberProgress::Held(_),
            ) => MemberProgress::Joined(self.id),
            _ => progress,
        };
        for claim in &self.claims {
            claim.update(progress);
        }
    }

    fn values(&self) -> Option<&Arc<Values>> {
        match &self.inputs {
            JobInputs::Listed(Some(values)) | JobInputs::Given(values) => Some(values),
            _ => None,
        }
    }

    fn merge(&mut self, other: &mut Job) -> bool {
        if self.script != other.script || self.values() != other.values() {
            return false;
        }
        if self.origin == Origin::Setup || other.origin == Origin::Account {
            self.origin = other.origin;
        }
        self.latest = self.latest.max(other.latest);
        self.claims.retain(|claim| claim.wanted());
        self.claims.append(&mut other.claims);
        self.publish(MemberProgress::Waiting(self.id));
        true
    }

    fn unclaimed(&mut self) -> bool {
        self.claims.retain(|claim| claim.wanted());
        self.origin == Origin::Setup && self.claims.is_empty()
    }

    fn follows_account(&self) -> bool {
        self.origin != Origin::Tab || !self.claims.is_empty()
    }

    fn frozen(&self) -> bool {
        self.claims.iter().any(|claim| claim.wanted())
    }

    fn listed(&self) -> bool {
        matches!(self.inputs, JobInputs::Listed(_))
    }

    fn supplied(&self) -> Option<Supplied> {
        match &self.inputs {
            JobInputs::StoreUnreadable => Some(Supplied::StoreUnreadable),
            _ => self
                .values()
                .map(|values| Supplied::Values((**values).clone())),
        }
    }

    fn row(&self, state: QueueState, include_values: bool) -> QueuedJob {
        let values = match &self.inputs {
            JobInputs::Listed(values) if include_values => values.as_deref().cloned(),
            _ => None,
        };
        QueuedJob {
            id: self.id,
            frozen: self.frozen(),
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
    pub(crate) replace: bool,
    pub(crate) claim: Option<Rc<JobClaim>>,
}

impl From<JobRequest> for Job {
    fn from(request: JobRequest) -> Self {
        let origin = if request.claim.is_some() {
            Origin::Setup
        } else {
            Origin::Account
        };
        Self {
            origin,
            ahead: request.replace,
            claims: request.claim.into_iter().collect(),
            ..Self::added(request.script, request.values)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Queue {
    ended: Vec<QueuedJob>,
    waiting: Vec<Job>,
    playing: bool,
}

impl Queue {
    pub(super) fn has_account_request(&self) -> bool {
        self.playing && self.waiting.iter().any(Job::follows_account)
    }

    pub(crate) fn next(&self) -> Option<&Path> {
        self.waiting.first().map(|job| job.script.as_path())
    }

    pub(super) fn latest_request(&self) -> Option<QueuedJobId> {
        self.waiting.iter().map(|job| job.latest).max()
    }

    pub(crate) fn enqueue_request(&mut self, request: JobRequest) {
        self.enqueue(request.into());
    }

    fn enqueue(&mut self, mut job: Job) {
        if job.ahead {
            self.waiting.retain_mut(|listed| !job.merge(listed));
            self.insert(0, job);
        } else if !self.waiting.iter_mut().any(|listed| listed.merge(&mut job)) {
            self.insert(self.waiting.len(), job);
        }
        self.play();
    }

    pub(super) fn withdraw(&mut self, id: QueuedJobId) -> bool {
        let before = self.waiting.len();
        self.waiting
            .retain_mut(|job| job.id != id || !job.unclaimed());
        self.waiting.len() < before
    }

    pub(super) fn take(&mut self, mut pending_jobs: Queue) {
        if self.playing {
            pending_jobs.play();
        }
        let (mut ahead, mut behind): (Vec<Job>, Vec<Job>) =
            pending_jobs.waiting.into_iter().partition(|job| job.ahead);
        self.waiting
            .retain_mut(|job| !ahead.iter_mut().any(|incoming| incoming.merge(job)));
        behind.retain_mut(|job| !self.waiting.iter_mut().any(|listed| listed.merge(job)));
        self.waiting.splice(0..0, ahead);
        self.waiting.append(&mut behind);
        self.play();
    }

    fn release(&mut self) -> Queue {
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
        self.insert(self.waiting.len(), Job::added(script, Arc::new(values)))
    }

    fn insert(&mut self, at: usize, job: Job) -> QueuedJobId {
        let id = job.id;
        job.publish(MemberProgress::Waiting(id));
        self.waiting.insert(at, job);
        id
    }

    pub(crate) fn play(&mut self) {
        self.resume(false);
    }

    pub(super) fn resume(&mut self, active: bool) {
        if !self.playing {
            for job in &self.waiting {
                job.publish(MemberProgress::Waiting(job.id));
            }
        }
        self.playing = active || !self.waiting.is_empty();
    }

    pub(crate) fn pause(&mut self) {
        self.playing = false;
        for job in &self.waiting {
            job.publish(MemberProgress::Paused(job.id));
        }
    }

    pub(crate) fn set_values(&mut self, id: QueuedJobId, values: Option<Values>) {
        if let Some(job) = self.waiting.iter_mut().find(|job| job.id == id)
            && !job.frozen()
        {
            job.inputs = JobInputs::Listed(values.map(Arc::new));
        }
    }

    pub(crate) fn move_entry(&mut self, id: QueuedJobId, to: QueuedJobId) {
        let place = |id| self.waiting.iter().position(|job| job.id == id);
        if let (Some(from), Some(to)) = (place(id), place(to)) {
            let job = self.waiting.remove(from);
            self.waiting.insert(to, job);
        }
    }

    pub(crate) fn remove(&mut self, id: QueuedJobId) {
        self.waiting.retain(|job| job.id != id);
        self.ended.retain(|entry| entry.id != id);
    }

    pub(crate) fn clear(&mut self) {
        self.waiting.clear();
        self.ended.clear();
    }

    pub(crate) fn clear_waiting(&mut self) {
        self.waiting.clear();
    }

    pub(crate) fn clear_finished(&mut self) {
        self.ended.clear();
    }

    fn finish(&mut self, job: &Job, outcome: &Outcome, took: Duration) {
        if job.listed() {
            self.ended.push(job.row(
                QueueState::Ended {
                    outcome: outcome.clone(),
                    took,
                },
                true,
            ));
        }
    }

    fn take_next(&mut self) -> Option<Job> {
        match self.waiting.first() {
            None => {
                self.playing = false;
                None
            }
            Some(job) if job.inputs == JobInputs::Listed(None) => None,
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
        since: Instant,
    },
    Running {
        job: Job,
        character: Option<AccountId>,
        run: R,
        since: Instant,
    },
    Stopping {
        job: Job,
        character: Option<AccountId>,
        run: R,
        since: Instant,
        why: StopReason,
    },
    Held {
        job: Job,
        character: AccountId,
        until: ResumeCondition,
        since: Instant,
    },
    Ended(Ending),
}

impl<R> JobState<R> {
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

    fn active_job(&mut self) -> Option<(&mut Job, Option<&AccountId>)> {
        match self {
            Self::Starting { job, character, .. }
            | Self::Running { job, character, .. }
            | Self::Stopping { job, character, .. } => Some((job, character.as_ref())),
            Self::Held { job, character, .. } => Some((job, Some(character))),
            _ => None,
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
    at: Instant,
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
    Replaced { by: PathBuf, start: OnLoad },
    Watchdog(WatchdogAction),
    ConnectionLost,
    CharacterChanged,
}

impl StopReason {
    fn then(self, later: StopReason) -> StopReason {
        match (self, later) {
            (_, later @ StopReason::Replaced { .. }) => later,
            (StopReason::Replaced { by, .. }, StopReason::User | StopReason::CharacterChanged) => {
                StopReason::Replaced {
                    by,
                    start: OnLoad::Idle,
                }
            }
            (
                first @ (StopReason::Replaced { .. }
                | StopReason::User
                | StopReason::CharacterChanged),
                _,
            ) => first,
            (_, later) => later,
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum ResumeCondition {
    Online,
    Dropped,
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
    pub(crate) now: Instant,
    pub(crate) online: bool,
    pub(crate) safe: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptPhase {
    Loaded,
    Queued,
    Held,
    Asking,
    Starting,
    Running,
    NeedsInput,
    Stopping,
    Finished,
    Exited,
    Stopped,
    Failed(Arc<str>),
    Killed(Limit),
}

impl ScriptPhase {
    pub(crate) fn ended(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Completed => ScriptPhase::Finished,
            Outcome::Exited { .. } => ScriptPhase::Exited,
            Outcome::Stopped => ScriptPhase::Stopped,
            Outcome::Failed { message, .. } => ScriptPhase::Failed(message.as_str().into()),
            Outcome::Killed(limit) => ScriptPhase::Killed(*limit),
        }
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        match self {
            ScriptPhase::Failed(message) => Some(message),
            ScriptPhase::Killed(Limit::Turn) => {
                Some("Stopped for running too long without waiting")
            }
            ScriptPhase::Killed(Limit::Memory) => Some("Stopped for using too much memory"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptSummary {
    pub(crate) entry: PathBuf,
    pub(crate) phase: ScriptPhase,
    pub(crate) since: Option<Instant>,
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
    pub(crate) asks: bool,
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
            asks: false,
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
        let starting = matches!(phase, ScriptPhase::Asking | ScriptPhase::Starting);
        let run = matches!(phase, ScriptPhase::Running | ScriptPhase::NeedsInput);
        let stopping = phase == ScriptPhase::Stopping;
        let waits = matches!(phase, ScriptPhase::Queued | ScriptPhase::Held);
        let busy = starting || run || stopping || phase == ScriptPhase::Held;
        Self {
            running: starting || run || stopping,
            engaged: starting || run,
            keeps: starting || run || phase == ScriptPhase::Held,
            live: run || stopping,
            asks: matches!(phase, ScriptPhase::Asking | ScriptPhase::NeedsInput),
            can_run: !busy,
            can_retry: phase.failure().is_some(),
            can_stop: starting || run || waits,
            shown: Some(ScriptSummary {
                entry: entry.into(),
                phase,
                since,
            }),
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
            ) => (Some(run), Some((job, since.elapsed()))),
            Some(JobState::Starting {
                job,
                since,
                step: StartStep::Retreating { .. } | StartStep::Launching { .. },
                ..
            }) => (None, Some((job, since.elapsed()))),
            Some(JobState::Held { job, .. }) => (None, Some((job, Duration::ZERO))),
            _ => (None, None),
        };
        let stopped = stopped.map(|(job, took)| {
            self.queue.finish(&job, &Outcome::Stopped, took);
            job.script
        });
        self.queue.pause();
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
                self.queue.pause();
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
            self.publish();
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

    fn kept_job(&mut self) -> Option<&mut Job> {
        let (job, character) = self.current.as_mut()?.active_job()?;
        (self.status.keeps && (character.is_none() || character == self.owner.as_ref()))
            .then_some(job)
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

    pub(crate) fn needs_login(&mut self) -> bool {
        (self.queue.playing && !self.queue.waiting.is_empty()) || self.kept_job().is_some()
    }

    fn join_current(&mut self, job: &mut Job) -> bool {
        job.origin == Origin::Setup && self.kept_job().is_some_and(|current| current.merge(job))
    }

    pub(crate) fn take(&mut self, mut pending_jobs: Queue, tab: &Tab) -> Vec<Effect> {
        pending_jobs
            .waiting
            .retain_mut(|job| !self.join_current(job));
        if pending_jobs.waiting.is_empty() {
            self.publish_claims();
            return Vec::new();
        }
        self.edit(|queue| queue.take(pending_jobs), tab)
    }

    pub(crate) fn enqueue(&mut self, request: JobRequest, tab: &Tab) -> Vec<Effect> {
        let mut job = Job::from(request);
        if !job.ahead && self.join_current(&mut job) {
            self.publish_claims();
            return Vec::new();
        }
        let skips = job.ahead && !self.status.can_run;
        let mut effects = self.edit(|queue| queue.enqueue(job), tab);
        if skips {
            effects.extend(self.handle(JobEvent::Skip, tab));
        }
        effects
    }

    pub(crate) fn withdraw(&mut self, id: QueuedJobId, tab: &Tab) -> Vec<Effect> {
        if let Some((job, _)) = self.current.as_mut().and_then(JobState::active_job)
            && job.id == id
        {
            if !job.unclaimed() {
                return Vec::new();
            }
            let stop = if self.queue.waiting.is_empty() {
                JobEvent::Stop
            } else {
                JobEvent::Skip
            };
            return self.handle(stop, tab);
        }
        let keeps_playing = self.kept_job().is_some_and(|job| job.listed());
        self.edit(
            |queue| {
                if queue.withdraw(id) && !keeps_playing && queue.waiting.is_empty() {
                    queue.pause();
                }
            },
            tab,
        )
    }

    fn publish_claims(&self) {
        if let Some(job) = self.current.as_ref().and_then(JobState::job)
            && !job.claims.is_empty()
        {
            job.publish(if self.status.engaged {
                MemberProgress::Running(job.id)
            } else if self.status.keeps {
                MemberProgress::Held(job.id)
            } else if matches!(self.current, Some(JobState::Ended(_))) {
                MemberProgress::Failed
            } else {
                MemberProgress::Inactive
            });
        }
    }

    fn publish(&mut self) {
        self.status = Arc::new(self.fresh());
        self.publish_claims();
    }

    fn fresh(&self) -> ScriptStatus {
        let at = |job: &Job, phase, since: &Instant| ScriptSummary {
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
                    waiting: self.queue.waiting.len(),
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
                    Some(at(job, ScriptPhase::Starting, since)),
                    after.as_ref().map(Ending::shown),
                ),
                StartStep::Asking { after } => (
                    Some(at(job, ScriptPhase::Asking, since)),
                    after.as_ref().map(Ending::shown),
                ),
                StartStep::Retreating { .. } | StartStep::Launching { .. } => (
                    Some(at(job, ScriptPhase::Starting, since)),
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
                let walking = self.leaving.is_some().then(|| ScriptSummary {
                    phase: ScriptPhase::Stopping,
                    ..ended.clone()
                });
                (Some(walking.unwrap_or_else(|| ended.clone())), Some(ended))
            }
        };
        let busy = self.busy();
        let held = matches!(self.current, Some(JobState::Held { .. }));
        let halted = matches!(&self.current, Some(JobState::Stopping { why, .. }) if why.halts());
        let next = self.queue.waiting.first().filter(|_| self.queue.playing);
        let queued = next.filter(|_| !busy).map(|job| ScriptSummary {
            entry: job.script.clone(),
            phase: ScriptPhase::Queued,
            since: None,
        });
        let watched = match &self.current {
            Some(JobState::Running { since, .. }) if !self.asked => Some(*since),
            _ => None,
        };
        let listed = self.listed().is_some();
        let asks = match &self.current {
            Some(JobState::Starting { step, .. }) => matches!(step, StartStep::Asking { .. }),
            Some(JobState::Running { .. }) => self.asked,
            _ => false,
        };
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
            shown: queued.or(current),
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
            waiting: self.queue.waiting.len(),
            playing: self.queue.playing,
            running: busy && !held,
            engaged: matches!(
                self.current,
                Some(JobState::Starting { .. } | JobState::Running { .. })
            ),
            keeps,
            live: self.run().is_some(),
            asks,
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
        self.queue.pause();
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
                if job.unclaimed() {
                    job.origin = Origin::Tab;
                }
                let id = QueuedJobId::next();
                let job = Job {
                    id,
                    latest: id,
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
                effects.push(Effect::Unask);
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
            (at, at + self.queue.waiting.len())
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
        if self.queue.playing && (character.is_none() || character == self.owner) {
            self.queue
                .waiting
                .retain_mut(|waiting| waiting.origin != Origin::Setup || !job.merge(waiting));
            self.queue.playing = !self.queue.waiting.is_empty();
        }
        self.start(job, character, None, tab, effects);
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
                let took = tab.now.saturating_duration_since(since);
                self.end(job, outcome, Some(took), tab, effects);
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
        let took = Some(tab.now.saturating_duration_since(since));
        let stopped = outcome == Outcome::Stopped;
        match (why, character) {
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
                self.end(job, outcome, took, tab, effects);
                self.open(by, start, tab, effects);
            }
            _ => self.end(job, outcome, took, tab, effects),
        }
        ran
    }

    fn stop(&mut self, why: StopReason, tab: &Tab, effects: &mut Vec<Effect>) {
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
                    character,
                    run,
                    since,
                    why,
                });
            }
            Some(JobState::Stopping {
                job,
                character,
                run,
                since,
                why: first,
            }) => {
                self.current = Some(JobState::Stopping {
                    job,
                    character,
                    run,
                    since,
                    why: first.then(why),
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
                    let took = tab.now.saturating_duration_since(since);
                    self.end(job, Outcome::Stopped, Some(took), tab, effects);
                }
            },
            Some(JobState::Held { job, .. }) => {
                self.end(job, Outcome::Stopped, Some(Duration::ZERO), tab, effects);
            }
            current => self.current = current,
        }
    }

    fn end(
        &mut self,
        mut job: Job,
        outcome: Outcome,
        took: Option<Duration>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        if matches!(outcome, Outcome::Completed | Outcome::Exited { .. }) {
            job.publish(MemberProgress::Finished(tab.now));
        }
        if !matches!(outcome, Outcome::Failed { .. } | Outcome::Killed(_)) {
            job.claims.clear();
        }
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
        self.queue.finish(&job, &outcome, took.unwrap_or_default());
        if let Outcome::Exited { logout, close_tab } = outcome
            && (logout || close_tab)
        {
            self.queue.pause();
        }
        self.current = Some(JobState::Ended(Ending {
            job,
            outcome,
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
            }) if since == fired.run => {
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
        if let Some((job, _)) = self.current.as_mut().and_then(JobState::active_job) {
            job.claims.clear();
        }
        if let Some(
            JobState::Ended(ending)
            | JobState::Starting {
                step:
                    StartStep::Checking {
                        after: Some(ending),
                    }
                    | StartStep::Asking {
                        after: Some(ending),
                    },
                ..
            },
        ) = &mut self.current
        {
            ending.job.claims.clear();
        }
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
            self.queue.pause();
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
        self.queue.pause();
        self.stop(StopReason::CharacterChanged, tab, effects);
        false
    }

    fn offline(&mut self, lost: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let lost = self.owner.clone().filter(|_| lost);
        match (self.current.take(), lost) {
            (
                Some(JobState::Held {
                    job,
                    character,
                    until: ResumeCondition::Dropped,
                    since,
                }),
                _,
            ) => {
                self.current = Some(JobState::Held {
                    job,
                    character,
                    until: ResumeCondition::Online,
                    since,
                });
            }
            (
                Some(JobState::Running {
                    job,
                    character,
                    run,
                    since,
                }),
                Some(owner),
            ) => {
                effects.push(Effect::Stop);
                self.current = Some(JobState::Stopping {
                    job,
                    character: Some(character.unwrap_or(owner)),
                    run,
                    since,
                    why: StopReason::ConnectionLost,
                });
            }
            (
                Some(JobState::Starting {
                    job,
                    character,
                    step: StartStep::Retreating { .. },
                    ..
                }),
                Some(owner),
            ) => {
                effects.push(Effect::Log(job.script.clone(), RunEvent::Interrupted));
                self.current = Some(JobState::Held {
                    job,
                    character: character.unwrap_or(owner),
                    until: ResumeCondition::Online,
                    since: tab.now,
                });
            }
            (current, _) => self.current = current,
        }
    }

    fn advance(&mut self, ran: Option<&PathBuf>, tab: &Tab, effects: &mut Vec<Effect>) {
        let Some(who) = self.online_as(tab) else {
            return;
        };
        if let Some(JobState::Held {
            until: ResumeCondition::Online,
            ..
        }) = &self.current
            && let Some(JobState::Held { job, character, .. }) = self.current.take()
        {
            if character == who {
                self.start(job, Some(character), None, tab, effects);
            } else {
                effects.push(Effect::Log(job.script.clone(), RunEvent::NotRestarted));
                self.queue.pause();
                self.end(job, Outcome::Stopped, None, tab, effects);
            }
        }
        if !self.busy()
            && self.queue.playing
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

    pub(super) fn latest_request(&self) -> Option<QueuedJobId> {
        match self.current.as_ref().filter(|_| self.busy()) {
            Some(current) => current.job().map(|job| job.latest),
            None if self.queue.playing => self.queue.waiting.first().map(|job| job.latest),
            None => None,
        }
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

    pub(crate) fn preset(&self) -> Option<uuid::Uuid> {
        self.current
            .as_ref()?
            .job()?
            .claims
            .iter()
            .find_map(|claim| claim.1)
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

    pub(crate) fn asking(&self, id: QueuedJobId) -> bool {
        matches!(
            &self.current,
            Some(JobState::Starting { job, step: StartStep::Asking { .. }, .. }) if job.id == id
        )
    }

    pub(crate) fn entries(&self) -> Vec<QueuedJob> {
        self.queue
            .ended
            .iter()
            .cloned()
            .chain(self.live_rows(true))
            .collect()
    }

    pub(super) fn summaries(
        &self,
    ) -> impl Iterator<Item = (QueuedJobId, PathBuf, ScriptPhase, Option<Duration>, bool)> {
        let ended = self.queue.ended.iter().map(|job| {
            let QueueState::Ended { outcome, took } = &job.state else {
                unreachable!()
            };
            (
                job.id,
                job.script.clone(),
                ScriptPhase::ended(outcome),
                Some(*took),
                job.frozen,
            )
        });
        ended.chain(self.live_rows(false).map(|job| {
            let phase = match job.state {
                QueueState::Waiting => ScriptPhase::Queued,
                QueueState::Underway(phase) => phase,
                QueueState::Ended { .. } => unreachable!(),
            };
            (job.id, job.script, phase, None, job.frozen)
        }))
    }

    pub(super) fn frozen_matches(&self, cached: impl Iterator<Item = bool>) -> bool {
        self.listed()
            .into_iter()
            .chain(&self.queue.waiting)
            .map(Job::frozen)
            .eq(cached.skip(self.queue.ended.len()))
    }

    fn live_rows(&self, include_values: bool) -> impl Iterator<Item = QueuedJob> {
        let shown = self.status.shown.as_ref();
        let underway = self
            .listed()
            .zip(shown)
            .map(|(job, shown)| job.row(QueueState::Underway(shown.phase.clone()), include_values));
        let waiting = self
            .queue
            .waiting
            .iter()
            .map(move |job| job.row(QueueState::Waiting, include_values));
        underway.into_iter().chain(waiting)
    }

    pub(crate) fn movable_target(&self, id: QueuedJobId, index: usize) -> Option<QueuedJobId> {
        let waiting = &self.queue.waiting;
        if !waiting.iter().any(|job| job.id == id) {
            return None;
        }
        let pinned = self.queue.ended.len() + usize::from(self.listed().is_some());
        Some(waiting.get(index.checked_sub(pinned)?)?.id)
    }

    pub(crate) fn removable(&self, id: QueuedJobId) -> bool {
        self.queue.waiting.iter().any(|job| job.id == id)
            || self.queue.ended.iter().any(|job| job.id == id)
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = QueuedJobId> {
        let ended = self.queue.ended.iter().map(|entry| entry.id);
        let running = self.listed().map(|job| job.id);
        let waiting = self.queue.waiting.iter().map(|job| job.id);
        ended.chain(running).chain(waiting)
    }

    pub(super) fn has_active_row(&self) -> bool {
        self.listed().is_some()
    }

    fn listed(&self) -> Option<&Job> {
        match &self.current {
            Some(
                JobState::Starting { job, .. }
                | JobState::Running { job, .. }
                | JobState::Stopping { job, .. }
                | JobState::Held { job, .. },
            ) if job.listed() => Some(job),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
