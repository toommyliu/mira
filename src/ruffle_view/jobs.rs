use std::{
    mem,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::SharedString;

use super::{
    queue::{Entry, EntryId, State},
    requests::{Claim, Progress},
    script_log::Event as Logged,
};
use crate::{
    accounts::AccountId,
    automation::watchdog::{Action, Fired},
    script_inputs::{Supplied, Values},
    scripting::{Launch, Limit, Outcome},
};

#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: EntryId,
    script: PathBuf,
    inputs: Inputs,
    origin: Origin,
    claims: Vec<Rc<Claim>>,
    ahead: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    Tab,
    Account,
    Setup,
}

#[derive(Debug, Clone, PartialEq)]
enum Inputs {
    Listed(Option<Values>),
    Saved,
    Given(Supplied),
}

impl Job {
    fn new(script: PathBuf, inputs: Inputs) -> Self {
        Self {
            id: EntryId::next(),
            script,
            inputs,
            origin: Origin::Tab,
            claims: Vec::new(),
            ahead: false,
        }
    }

    fn added(script: PathBuf, values: Values) -> Self {
        Self::new(script, Inputs::Listed(Some(values)))
    }

    fn publish(&self, progress: Progress) {
        let progress = match (self.origin, progress) {
            (
                Origin::Tab | Origin::Account,
                Progress::Waiting(_) | Progress::Running(_) | Progress::Held(_),
            ) => Progress::Joined(self.id),
            _ => progress,
        };
        for claim in &self.claims {
            claim.update(progress);
        }
    }

    fn values(&self) -> Option<&Values> {
        match &self.inputs {
            Inputs::Listed(Some(values)) | Inputs::Given(Supplied::Values(values)) => Some(values),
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
        self.claims.retain(|claim| claim.wanted());
        self.claims.append(&mut other.claims);
        self.publish(Progress::Waiting(self.id));
        true
    }

    fn unclaimed(&mut self) -> bool {
        self.claims.retain(|claim| claim.wanted());
        self.origin == Origin::Setup && self.claims.is_empty()
    }

    fn follows_account(&self) -> bool {
        self.origin != Origin::Tab || !self.claims.is_empty()
    }

    fn listed(&self) -> bool {
        matches!(self.inputs, Inputs::Listed(_))
    }

    fn supplied(&self) -> Option<Supplied> {
        match &self.inputs {
            Inputs::Listed(values) => values.clone().map(Supplied::Values),
            Inputs::Saved => None,
            Inputs::Given(inputs) => Some(inputs.clone()),
        }
    }

    fn row(&self, state: State) -> Entry {
        let values = match &self.inputs {
            Inputs::Listed(values) => values.clone(),
            Inputs::Saved | Inputs::Given(_) => None,
        };
        Entry {
            id: self.id,
            frozen: self.claims.iter().any(|c| c.wanted()),
            script: self.script.clone(),
            values,
            state,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Asked {
    pub(super) script: PathBuf,
    pub(super) values: Values,
    pub(super) replace: bool,
    pub(super) claim: Option<Rc<Claim>>,
}

impl From<Asked> for Job {
    fn from(asked: Asked) -> Self {
        let origin = if asked.claim.is_some() {
            Origin::Setup
        } else {
            Origin::Account
        };
        Self {
            origin,
            ahead: asked.replace,
            claims: asked.claim.into_iter().collect(),
            ..Self::added(asked.script, asked.values)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Queue {
    ended: Vec<Entry>,
    waiting: Vec<Job>,
    playing: bool,
}

impl Queue {
    pub(super) fn has_account_request(&self) -> bool {
        self.playing && self.waiting.iter().any(Job::follows_account)
    }

    pub(super) fn next(&self) -> Option<&Path> {
        self.waiting.first().map(|job| job.script.as_path())
    }

    pub(super) fn ask(&mut self, asked: Asked) {
        self.enqueue(asked.into());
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

    pub(super) fn withdraw(&mut self, id: EntryId) -> bool {
        let before = self.waiting.len();
        self.waiting
            .retain_mut(|job| job.id != id || !job.unclaimed());
        self.waiting.len() < before
    }

    pub(super) fn take(&mut self, mut asked: Queue) {
        if self.playing {
            asked.play();
        }
        let (mut ahead, mut behind): (Vec<Job>, Vec<Job>) =
            asked.waiting.into_iter().partition(|job| job.ahead);
        self.waiting
            .retain_mut(|job| !ahead.iter_mut().any(|asked| asked.merge(job)));
        behind.retain_mut(|job| !self.waiting.iter_mut().any(|listed| listed.merge(job)));
        self.waiting.splice(0..0, ahead);
        self.waiting.append(&mut behind);
        self.play();
    }

    fn release(&mut self) -> Queue {
        let (asked, own) = mem::take(&mut self.waiting)
            .into_iter()
            .partition(Job::follows_account);
        self.waiting = own;
        Queue {
            waiting: asked,
            playing: self.playing,
            ..Queue::default()
        }
    }

    pub(super) fn add(&mut self, script: PathBuf, values: Values) -> EntryId {
        self.insert(self.waiting.len(), Job::added(script, values))
    }

    fn insert(&mut self, at: usize, job: Job) -> EntryId {
        let id = job.id;
        job.publish(Progress::Waiting(id));
        self.waiting.insert(at, job);
        id
    }

    pub(super) fn play(&mut self) {
        if !self.playing {
            for job in &self.waiting {
                job.publish(Progress::Waiting(job.id));
            }
        }
        self.playing = !self.waiting.is_empty();
    }

    fn pause(&mut self) {
        self.playing = false;
        for job in &self.waiting {
            job.publish(Progress::Paused(job.id));
        }
    }

    pub(super) fn set_values(&mut self, id: EntryId, values: Option<Values>) {
        if let Some(job) = self.waiting.iter_mut().find(|job| job.id == id)
            && !job.claims.iter().any(|c| c.wanted())
        {
            job.inputs = Inputs::Listed(values);
        }
    }

    pub(super) fn move_entry(&mut self, id: EntryId, to: EntryId) {
        let place = |id| self.waiting.iter().position(|job| job.id == id);
        if let (Some(from), Some(to)) = (place(id), place(to)) {
            let job = self.waiting.remove(from);
            self.waiting.insert(to, job);
        }
    }

    pub(super) fn remove(&mut self, id: EntryId) {
        self.waiting.retain(|job| job.id != id);
        self.ended.retain(|entry| entry.id != id);
    }

    pub(super) fn clear(&mut self) {
        self.waiting.clear();
        self.ended.clear();
    }

    pub(super) fn clear_finished(&mut self) {
        self.ended.clear();
    }

    fn finish(&mut self, job: &Job, outcome: &Outcome, took: Duration) {
        if job.listed() {
            self.ended.push(job.row(State::Ended {
                outcome: outcome.clone(),
                took,
            }));
        }
    }

    fn take_next(&mut self) -> Option<Job> {
        match self.waiting.first() {
            None => {
                self.playing = false;
                None
            }
            Some(job) if job.inputs == Inputs::Listed(None) => None,
            Some(_) => Some(self.waiting.remove(0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Current<R> {
    Disabled {
        stopping: Option<R>,
        last: Option<Shown>,
    },
    Loaded {
        script: PathBuf,
    },
    Starting {
        job: Job,
        character: Option<AccountId>,
        step: Step,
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
        why: Why,
    },
    Held {
        job: Job,
        character: AccountId,
        until: Until,
        since: Instant,
    },
    Ended(Ending),
}

impl<R> Current<R> {
    fn job(&self) -> Option<&Job> {
        match self {
            Current::Disabled { .. } | Current::Loaded { .. } => None,
            Current::Starting { job, .. }
            | Current::Running { job, .. }
            | Current::Stopping { job, .. }
            | Current::Held { job, .. }
            | Current::Ended(Ending { job, .. }) => Some(job),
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
        after.map_or(Current::Loaded { script: job.script }, Current::Ended)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Ending {
    job: Job,
    outcome: Outcome,
    at: Instant,
}

impl Ending {
    fn shown(&self) -> Shown {
        Shown {
            entry: self.job.script.clone(),
            phase: ScriptPhase::ended(&self.outcome),
            since: Some(self.at),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Checking { after: Option<Ending> },
    Asking { after: Option<Ending> },
    Retreating { launch: Launch, walk: RetreatId },
    Launching { follows: Option<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RetreatId(u64);

#[derive(Debug, Clone, PartialEq)]
struct Leaving {
    walk: RetreatId,
    script: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
enum Why {
    User,
    Skipped,
    Replaced { by: PathBuf, start: bool },
    Watchdog(Action),
    ConnectionLost,
    CharacterChanged,
}

impl Why {
    fn then(self, later: Why) -> Why {
        match (self, later) {
            (_, later @ Why::Replaced { .. }) => later,
            (Why::Replaced { by, .. }, Why::User | Why::CharacterChanged) => {
                Why::Replaced { by, start: false }
            }
            (first @ (Why::Replaced { .. } | Why::User | Why::CharacterChanged), _) => first,
            (_, later) => later,
        }
    }

    fn halts(&self) -> bool {
        matches!(
            self,
            Why::User | Why::CharacterChanged | Why::Replaced { start: false, .. }
        )
    }

    fn restarts(&self) -> bool {
        matches!(self, Why::Watchdog(_) | Why::ConnectionLost)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Until {
    Online,
    Dropped,
}

#[derive(Debug)]
pub(super) enum Event<R> {
    Load {
        script: PathBuf,
        start: bool,
    },
    Start {
        again: bool,
    },
    Run(Launch),
    Checked {
        id: EntryId,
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
        action: Action,
    },
    SigningIn(AccountId),
    Identified(AccountId),
    Offline {
        lost: bool,
    },
    Online,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Effect {
    Check {
        id: EntryId,
        script: PathBuf,
    },
    Unask,
    Retreat(RetreatId),
    Recall(RetreatId),
    Launch(Launch),
    Stop,
    Refuse,
    Relog,
    Log(PathBuf, Logged),
    Ended {
        id: EntryId,
        script: PathBuf,
        outcome: Outcome,
    },
    Return {
        account: AccountId,
        asked: Queue,
    },
}

pub(super) struct Tab {
    pub(super) now: Instant,
    pub(super) online: bool,
    pub(super) safe: bool,
}

#[derive(Clone, Debug, PartialEq)]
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
    Failed(SharedString),
    Killed(Limit),
}

impl ScriptPhase {
    pub(super) fn ended(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Completed => ScriptPhase::Finished,
            Outcome::Exited { .. } => ScriptPhase::Exited,
            Outcome::Stopped => ScriptPhase::Stopped,
            Outcome::Failed { message, .. } => ScriptPhase::Failed(message.into()),
            Outcome::Killed(limit) => ScriptPhase::Killed(*limit),
        }
    }

    pub(crate) fn failure(&self) -> Option<SharedString> {
        match self {
            ScriptPhase::Failed(message) => Some(message.clone()),
            ScriptPhase::Killed(Limit::Turn) => {
                Some("Stopped for running too long without waiting".into())
            }
            ScriptPhase::Killed(Limit::Memory) => Some("Stopped for using too much memory".into()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    pub(crate) entry: PathBuf,
    pub(crate) phase: ScriptPhase,
    pub(crate) since: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScriptStatus {
    pub(crate) input_hash: Option<u64>,
    pub(crate) shown: Option<Shown>,
    pub(crate) left: Option<Shown>,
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

pub(super) fn input_hash(values: &Values) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    values.hash(&mut hash);
    hash.finish()
}

impl Default for ScriptStatus {
    fn default() -> Self {
        Self {
            input_hash: None,
            shown: None,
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
            shown: Some(Shown {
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
    pub(super) fn publish_as(&mut self, status: ScriptStatus) {
        self.status = Arc::new(status);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Jobs<R> {
    current: Option<Current<R>>,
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
    pub(super) fn disable(&mut self) -> Option<PathBuf> {
        let (stopping, stopped) = match self.current.take() {
            Some(
                Current::Running {
                    run, job, since, ..
                }
                | Current::Stopping {
                    run, job, since, ..
                },
            ) => (Some(run), Some((job, since.elapsed()))),
            Some(Current::Starting {
                job,
                since,
                step: Step::Retreating { .. } | Step::Launching { .. },
                ..
            }) => (None, Some((job, since.elapsed()))),
            Some(Current::Held { job, .. }) => (None, Some((job, Duration::ZERO))),
            _ => (None, None),
        };
        let stopped = stopped.map(|(job, took)| {
            self.queue.finish(&job, &Outcome::Stopped, took);
            job.script
        });
        self.queue.pause();
        self.leaving = None;
        self.current = Some(Current::Disabled {
            stopping,
            last: self.status.left.clone(),
        });
        self.publish();
        stopped
    }

    pub(super) fn ready_to_close(&self, tab: &Tab) -> bool {
        self.closing && (!tab.online || (self.run().is_none() && self.leaving.is_none()))
    }

    pub(super) fn handle(&mut self, event: Event<R>, tab: &Tab) -> Vec<Effect> {
        if self.closing && !matches!(event, Event::RunEnded(_) | Event::Retreated { .. }) {
            return Vec::new();
        }
        if let Some(Current::Disabled { stopping, .. }) = &mut self.current {
            if matches!(event, Event::RunEnded(_)) {
                *stopping = None;
            }
            return Vec::new();
        }
        let close = matches!(event, Event::Close);
        let named = matches!(event, Event::Identified(_)).then_some(self.queue.playing);
        let mut walking = self.retreat();
        let mut effects = Vec::new();
        let (mut ended, mut unwalked) = (None, None);
        let mut named_a_run = false;
        match event {
            Event::Load { script, start } => self.load(script, start, tab, &mut effects),
            Event::Start { again } => self.start_loaded(again, tab, &mut effects),
            Event::Run(launch) => self.run_with(launch, tab, &mut effects),
            Event::Checked { id, inputs } => self.checked(id, inputs, tab, &mut effects),
            Event::Unasked(script) => self.unasked(&script),
            Event::Retreated { walk, failed } => {
                if self.retreated(walk, failed, &mut effects) {
                    walking = None;
                }
            }
            Event::Launched(run) => unwalked = self.launched(run, tab, &mut effects),
            Event::RunEnded(outcome) => ended = self.run_ended(outcome, tab, &mut effects),
            Event::Stop | Event::Close => {
                self.closing = close;
                self.queue.pause();
                self.stop(Why::User, tab, &mut effects);
            }
            Event::Skip => self.stop(Why::Skipped, tab, &mut effects),
            Event::Watchdog { fired, action } => self.watchdog(fired, action, tab, &mut effects),
            Event::SigningIn(account) => {
                self.change_hands(&account, &mut effects);
            }
            Event::Identified(character) => {
                named_a_run = self.identified(character, tab, &mut effects);
            }
            Event::Offline { lost } => self.offline(lost, tab, &mut effects),
            Event::Online => {}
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
        // The game names the character on every move packet. Skip publication when the
        // run, its ownership and the queue are unchanged.
        if !effects.is_empty() || named != Some(self.queue.playing) || named_a_run {
            self.publish();
        }
        effects
    }

    pub(super) fn edit(&mut self, edit: impl FnOnce(&mut Queue), tab: &Tab) -> Vec<Effect> {
        if self.closing || matches!(self.current, Some(Current::Disabled { .. })) {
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

    pub(super) fn ask(&mut self, asked: bool) -> bool {
        if self.asked == asked {
            return false;
        }
        self.asked = asked;
        self.publish();
        true
    }

    pub(super) fn status(&self) -> &Arc<ScriptStatus> {
        &self.status
    }

    fn kept_job(&mut self) -> Option<&mut Job> {
        let (job, character) = self.current.as_mut()?.active_job()?;
        (self.status.keeps && (character.is_none() || character == self.owner.as_ref()))
            .then_some(job)
    }

    pub(super) fn has_account_request(&self) -> bool {
        if self.queue.has_account_request() {
            return true;
        }
        match &self.current {
            Some(Current::Held { job, character, .. }) => {
                self.owner.as_ref() == Some(character) && job.follows_account()
            }
            Some(current) if self.status.keeps => current.job().is_some_and(Job::follows_account),
            _ => false,
        }
    }

    pub(super) fn needs_login(&mut self) -> bool {
        (self.queue.playing && !self.queue.waiting.is_empty()) || self.kept_job().is_some()
    }

    fn join_current(&mut self, job: &mut Job) -> bool {
        job.origin == Origin::Setup && self.kept_job().is_some_and(|current| current.merge(job))
    }

    pub(super) fn take(&mut self, mut asked: Queue, tab: &Tab) -> Vec<Effect> {
        asked.waiting.retain_mut(|job| !self.join_current(job));
        if asked.waiting.is_empty() {
            self.publish_claims();
            return Vec::new();
        }
        self.edit(|queue| queue.take(asked), tab)
    }

    pub(super) fn enqueue(&mut self, asked: Asked, tab: &Tab) -> Vec<Effect> {
        let mut job = Job::from(asked);
        if !job.ahead && self.join_current(&mut job) {
            self.publish_claims();
            return Vec::new();
        }
        let skips = job.ahead && !self.status.can_run;
        let mut effects = self.edit(|queue| queue.enqueue(job), tab);
        if skips {
            effects.extend(self.handle(Event::Skip, tab));
        }
        effects
    }

    pub(super) fn withdraw(&mut self, id: EntryId, tab: &Tab) -> Vec<Effect> {
        if let Some((job, _)) = self.current.as_mut().and_then(Current::active_job)
            && job.id == id
        {
            if !job.unclaimed() {
                return Vec::new();
            }
            let stop = if self.queue.waiting.is_empty() {
                Event::Stop
            } else {
                Event::Skip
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
        if let Some(job) = self.current.as_ref().and_then(Current::job)
            && !job.claims.is_empty()
        {
            job.publish(if self.status.engaged {
                Progress::Running(job.id)
            } else if self.status.keeps {
                Progress::Held(job.id)
            } else if matches!(self.current, Some(Current::Ended(_))) {
                Progress::Failed
            } else {
                Progress::Inactive
            });
        }
    }

    fn publish(&mut self) {
        self.status = Arc::new(self.fresh());
        self.publish_claims();
    }

    fn fresh(&self) -> ScriptStatus {
        let at = |job: &Job, phase, since: &Instant| Shown {
            entry: job.script.clone(),
            phase,
            since: Some(*since),
        };
        let stopped = |job: &Job, since| Shown {
            entry: job.script.clone(),
            phase: ScriptPhase::Stopped,
            since,
        };
        let (current, left) = match &self.current {
            Some(Current::Disabled { last, .. }) => {
                return ScriptStatus {
                    shown: last.clone(),
                    left: last.clone(),
                    waiting: self.queue.waiting.len(),
                    can_run: false,
                    ..ScriptStatus::default()
                };
            }
            None => (None, None),
            Some(Current::Loaded { script }) => {
                let loaded = Shown {
                    entry: script.clone(),
                    phase: ScriptPhase::Loaded,
                    since: None,
                };
                (Some(loaded), None)
            }
            Some(Current::Starting {
                job, step, since, ..
            }) => match step {
                Step::Checking { after } => (
                    Some(at(job, ScriptPhase::Starting, since)),
                    after.as_ref().map(Ending::shown),
                ),
                Step::Asking { after } => (
                    Some(at(job, ScriptPhase::Asking, since)),
                    after.as_ref().map(Ending::shown),
                ),
                Step::Retreating { .. } | Step::Launching { .. } => (
                    Some(at(job, ScriptPhase::Starting, since)),
                    Some(stopped(job, None)),
                ),
            },
            Some(Current::Running { job, since, .. }) => {
                let phase = match self.asked {
                    true => ScriptPhase::NeedsInput,
                    false => ScriptPhase::Running,
                };
                (Some(at(job, phase, since)), Some(stopped(job, None)))
            }
            Some(Current::Stopping { job, since, .. }) => (
                Some(at(job, ScriptPhase::Stopping, since)),
                Some(stopped(job, None)),
            ),
            Some(Current::Held { job, since, .. }) => (
                Some(at(job, ScriptPhase::Held, since)),
                Some(stopped(job, Some(*since))),
            ),
            Some(Current::Ended(ending)) => {
                let ended = ending.shown();
                let walking = self.leaving.is_some().then(|| Shown {
                    phase: ScriptPhase::Stopping,
                    ..ended.clone()
                });
                (Some(walking.unwrap_or_else(|| ended.clone())), Some(ended))
            }
        };
        let busy = self.busy();
        let held = matches!(self.current, Some(Current::Held { .. }));
        let halted = matches!(&self.current, Some(Current::Stopping { why, .. }) if why.halts());
        let next = self.queue.waiting.first().filter(|_| self.queue.playing);
        let queued = next.filter(|_| !busy).map(|job| Shown {
            entry: job.script.clone(),
            phase: ScriptPhase::Queued,
            since: None,
        });
        let watched = match &self.current {
            Some(Current::Running { since, .. }) if !self.asked => Some(*since),
            _ => None,
        };
        let listed = self.listed().is_some();
        let asks = match &self.current {
            Some(Current::Starting { step, .. }) => matches!(step, Step::Asking { .. }),
            Some(Current::Running { .. }) => self.asked,
            _ => false,
        };
        let failed = matches!(
            &self.current,
            Some(Current::Ended(Ending {
                outcome: Outcome::Failed { .. } | Outcome::Killed(_),
                ..
            }))
        );
        let keeps = match &self.current {
            Some(Current::Stopping { why, character, .. }) => why.restarts() && character.is_some(),
            _ => busy,
        };
        let can_stop = (busy && !halted) || next.is_some();
        ScriptStatus {
            input_hash: match &self.current {
                Some(Current::Held { character, .. }) if Some(character) != self.owner.as_ref() => {
                    None
                }
                Some(current) if keeps => current.job().and_then(Job::values).map(input_hash),
                _ => None,
            },
            shown: queued.or(current),
            left,
            watched,
            waiting: self.queue.waiting.len(),
            playing: self.queue.playing,
            running: busy && !held,
            engaged: matches!(
                self.current,
                Some(Current::Starting { .. } | Current::Running { .. })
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
            Some(Current::Starting {
                step: Step::Retreating { walk, .. },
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

    fn load(&mut self, script: PathBuf, start: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        self.queue.pause();
        if self.run().is_some() {
            self.stop(Why::Replaced { by: script, start }, tab, effects);
        } else {
            self.cancel(tab, effects);
            self.open(script, start, tab, effects);
        }
    }

    fn open(&mut self, script: PathBuf, start: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        if !start || self.script() != Some(&script) {
            self.current = Some(Current::Loaded { script });
        }
        if start {
            self.start_loaded(false, tab, effects);
        }
    }

    fn start_loaded(&mut self, again: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let who = self.online_as(tab);
        match self.current.take() {
            Some(Current::Ended(Ending { mut job, .. })) if again => {
                let inputs = job.supplied().map_or(Inputs::Saved, Inputs::Given);
                if job.unclaimed() {
                    job.origin = Origin::Tab;
                }
                let job = Job {
                    id: EntryId::next(),
                    inputs,
                    ..job
                };
                self.start(job, who, None, tab, effects);
            }
            Some(Current::Ended(ending)) => {
                let job = Job::new(ending.job.script.clone(), Inputs::Saved);
                self.check(job, who, Some(ending), tab, effects);
            }
            Some(Current::Loaded { script }) => {
                let job = Job::new(script, Inputs::Saved);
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
        self.current = Some(Current::Starting {
            job,
            character,
            step: Step::Checking { after },
            since: tab.now,
        });
    }

    fn run_with(&mut self, launch: Launch, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(Current::Starting {
                job,
                character,
                step: Step::Asking { .. },
                ..
            }) if job.script == launch.entry => {
                self.start_checked(job, character, launch.inputs, tab, effects);
            }
            None | Some(Current::Loaded { .. } | Current::Ended(_)) => {
                let job = Job::new(launch.entry, Inputs::Given(launch.inputs));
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
        effects.push(Effect::Log(job.script.clone(), Logged::Started { place }));
        self.leaving = None;
        let step = if follows.is_none() && tab.safe {
            let walk = self.next_retreat();
            effects.push(Effect::Retreat(walk));
            Step::Retreating { launch, walk }
        } else {
            effects.push(Effect::Launch(launch));
            Step::Launching { follows }
        };
        self.current = Some(Current::Starting {
            job,
            character,
            step,
            since: tab.now,
        });
    }

    fn checked(
        &mut self,
        id: EntryId,
        inputs: Option<Supplied>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        match self.current.take() {
            Some(Current::Starting {
                job,
                character,
                step: Step::Checking { after },
                since,
            }) if job.id == id => match inputs {
                Some(inputs) => {
                    self.start_checked(job, character, inputs, tab, effects);
                }
                None => {
                    self.current = Some(Current::Starting {
                        job,
                        character,
                        step: Step::Asking { after },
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
        job.inputs = Inputs::Given(inputs);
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
            Some(Current::Starting {
                job,
                step: Step::Asking { after },
                ..
            }) if job.script == script => {
                self.current = Some(Current::unstarted(job, after));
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
        let failure =
            |script: PathBuf| failed.map(|error| Effect::Log(script, Logged::RetreatFailed(error)));
        match self.current.take() {
            Some(Current::Starting {
                job,
                character,
                step: Step::Retreating { launch, walk: sent },
                since,
            }) if sent == walk => {
                effects.extend(failure(job.script.clone()));
                effects.push(Effect::Launch(launch));
                self.current = Some(Current::Starting {
                    job,
                    character,
                    step: Step::Launching { follows: None },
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
                Some(Current::Starting {
                    job,
                    character,
                    step: Step::Launching { .. },
                    ..
                }),
                Ok(run),
            ) => {
                self.current = Some(Current::Running {
                    job,
                    character,
                    run,
                    since: tab.now,
                });
                None
            }
            (
                Some(Current::Starting {
                    job,
                    step: Step::Launching { follows },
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
            Some(Current::Running { job, since, .. }) => (job, None, since, None),
            Some(Current::Stopping {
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
            (Some(Why::Watchdog(action)), Some(character)) if stopped => {
                let until = match action {
                    Action::Restart => Until::Online,
                    Action::Relogin => {
                        effects.push(Effect::Relog);
                        Until::Dropped
                    }
                };
                self.current = Some(Current::Held {
                    job,
                    character,
                    until,
                    since: tab.now,
                });
            }
            (Some(Why::ConnectionLost), Some(character)) if stopped => {
                effects.push(Effect::Log(job.script.clone(), Logged::Interrupted));
                self.current = Some(Current::Held {
                    job,
                    character,
                    until: Until::Online,
                    since: tab.now,
                });
            }
            (Some(Why::Replaced { by, start }), _) => {
                self.end(job, outcome, took, tab, effects);
                self.open(by, start, tab, effects);
            }
            _ => self.end(job, outcome, took, tab, effects),
        }
        ran
    }

    fn stop(&mut self, why: Why, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(Current::Running {
                job,
                character,
                run,
                since,
            }) => {
                effects.push(Effect::Stop);
                self.current = Some(Current::Stopping {
                    job,
                    character,
                    run,
                    since,
                    why,
                });
            }
            Some(Current::Stopping {
                job,
                character,
                run,
                since,
                why: first,
            }) => {
                self.current = Some(Current::Stopping {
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
            Some(Current::Starting {
                job, step, since, ..
            }) => match step {
                Step::Checking { after } => self.current = Some(Current::unstarted(job, after)),
                Step::Asking { after } => {
                    effects.push(Effect::Unask);
                    self.current = Some(Current::unstarted(job, after));
                }
                Step::Retreating { .. } | Step::Launching { .. } => {
                    let took = tab.now.saturating_duration_since(since);
                    self.end(job, Outcome::Stopped, Some(took), tab, effects);
                }
            },
            Some(Current::Held { job, .. }) => {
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
            job.publish(Progress::Finished(tab.now));
        }
        if !matches!(outcome, Outcome::Failed { .. } | Outcome::Killed(_)) {
            job.claims.clear();
        }
        if let Some(took) = took {
            let ended = Logged::Ended {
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
        self.current = Some(Current::Ended(Ending {
            job,
            outcome,
            at: tab.now,
        }));
    }

    fn watchdog(&mut self, fired: Fired, action: Action, tab: &Tab, effects: &mut Vec<Effect>) {
        if !tab.online {
            return;
        }
        match self.current.take() {
            Some(Current::Running {
                job,
                character,
                run,
                since,
            }) if since == fired.run => {
                let watchdog = Logged::Watchdog { fired, action };
                effects.push(Effect::Log(job.script.clone(), watchdog));
                effects.push(Effect::Stop);
                self.current = Some(Current::Stopping {
                    job,
                    character: character.or_else(|| self.owner.clone()),
                    run,
                    since,
                    why: Why::Watchdog(action),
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
        if let Some((job, _)) = self.current.as_mut().and_then(Current::active_job) {
            job.claims.clear();
        }
        if let Some(
            Current::Ended(ending)
            | Current::Starting {
                step:
                    Step::Checking {
                        after: Some(ending),
                    }
                    | Step::Asking {
                        after: Some(ending),
                    },
                ..
            },
        ) = &mut self.current
        {
            ending.job.claims.clear();
        }
        let asked = self.queue.release();
        if asked.next().is_some() {
            effects.push(Effect::Return {
                account: from,
                asked,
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
            Current::Starting { job, character, .. }
            | Current::Running { job, character, .. }
            | Current::Stopping { job, character, .. },
        ) = &mut self.current
        else {
            return changed && matches!(self.current, Some(Current::Held { .. }));
        };
        let unnamed = character.is_none();
        if *character.get_or_insert_with(|| who.clone()) == who {
            return unnamed;
        }
        effects.push(Effect::Log(job.script.clone(), Logged::CharacterChanged));
        if self.run().is_some() {
            effects.push(Effect::Refuse);
        }
        self.queue.pause();
        self.stop(Why::CharacterChanged, tab, effects);
        false
    }

    fn offline(&mut self, lost: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let lost = self.owner.clone().filter(|_| lost);
        match (self.current.take(), lost) {
            (
                Some(Current::Held {
                    job,
                    character,
                    until: Until::Dropped,
                    since,
                }),
                _,
            ) => {
                self.current = Some(Current::Held {
                    job,
                    character,
                    until: Until::Online,
                    since,
                });
            }
            (
                Some(Current::Running {
                    job,
                    character,
                    run,
                    since,
                }),
                Some(owner),
            ) => {
                effects.push(Effect::Stop);
                self.current = Some(Current::Stopping {
                    job,
                    character: Some(character.unwrap_or(owner)),
                    run,
                    since,
                    why: Why::ConnectionLost,
                });
            }
            (
                Some(Current::Starting {
                    job,
                    character,
                    step: Step::Retreating { .. },
                    ..
                }),
                Some(owner),
            ) => {
                effects.push(Effect::Log(job.script.clone(), Logged::Interrupted));
                self.current = Some(Current::Held {
                    job,
                    character: character.unwrap_or(owner),
                    until: Until::Online,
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
        if let Some(Current::Held {
            until: Until::Online,
            ..
        }) = &self.current
            && let Some(Current::Held { job, character, .. }) = self.current.take()
        {
            if character == who {
                self.start(job, Some(character), None, tab, effects);
            } else {
                effects.push(Effect::Log(job.script.clone(), Logged::NotRestarted));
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
                Current::Starting { .. }
                    | Current::Running { .. }
                    | Current::Stopping { .. }
                    | Current::Held { .. }
            )
        )
    }

    pub(super) fn run(&self) -> Option<&R> {
        match &self.current {
            Some(Current::Running { run, .. } | Current::Stopping { run, .. }) => Some(run),
            _ => None,
        }
    }

    pub(super) fn script(&self) -> Option<&PathBuf> {
        match self.current.as_ref()? {
            Current::Loaded { script } => Some(script),
            current => current.job().map(|job| &job.script),
        }
    }

    pub(super) fn preset(&self) -> Option<uuid::Uuid> {
        self.current
            .as_ref()?
            .job()?
            .claims
            .iter()
            .find_map(|claim| claim.1)
    }

    pub(super) fn upcoming(&self) -> Option<&PathBuf> {
        match &self.current {
            Some(Current::Stopping {
                why: Why::Replaced { by, .. },
                ..
            }) => Some(by),
            _ => self.script(),
        }
    }

    pub(super) fn asking(&self, id: EntryId) -> bool {
        matches!(
            &self.current,
            Some(Current::Starting { job, step: Step::Asking { .. }, .. }) if job.id == id
        )
    }

    pub(super) fn entries(&self) -> Vec<Entry> {
        let ended = self.queue.ended.iter().cloned();
        let shown = self.status.shown.as_ref();
        let underway = self
            .listed()
            .zip(shown)
            .map(|(job, shown)| job.row(State::Underway(shown.phase.clone())));
        let waiting = self.queue.waiting.iter().map(|job| job.row(State::Waiting));
        ended.chain(underway).chain(waiting).collect()
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = EntryId> {
        let ended = self.queue.ended.iter().map(|entry| entry.id);
        let running = self.listed().map(|job| job.id);
        let waiting = self.queue.waiting.iter().map(|job| job.id);
        ended.chain(running).chain(waiting)
    }

    fn listed(&self) -> Option<&Job> {
        match &self.current {
            Some(
                Current::Starting { job, .. }
                | Current::Running { job, .. }
                | Current::Stopping { job, .. }
                | Current::Held { job, .. },
            ) if job.listed() => Some(job),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap, HashSet};

    use super::*;
    use crate::{automation::watchdog::Trigger, scripting::Limit};

    struct Scene {
        jobs: Jobs<u32>,
        tab: Tab,
        runs: u32,
        unlaunchable: Vec<PathBuf>,
        launches: Vec<Launch>,
        log: Vec<String>,
        done: Vec<Effect>,
    }

    fn launch(script: &str) -> Launch {
        Launch {
            entry: script.into(),
            inputs: given(),
        }
    }

    fn cut_short(script: &str) -> Option<Shown> {
        Some(Shown {
            entry: script.into(),
            phase: ScriptPhase::Stopped,
            since: None,
        })
    }

    fn load(script: &str, start: bool) -> Event<u32> {
        Event::Load {
            script: script.into(),
            start,
        }
    }

    const EXITED: Outcome = Outcome::Exited {
        logout: false,
        close_tab: false,
    };

    impl Scene {
        fn offline() -> Self {
            Self {
                jobs: Jobs::default(),
                tab: Tab {
                    now: Instant::now(),
                    online: false,
                    safe: false,
                },
                runs: 0,
                unlaunchable: Vec::new(),
                launches: Vec::new(),
                log: Vec::new(),
                done: Vec::new(),
            }
        }

        fn online(who: &str) -> Self {
            let mut scene = Self::offline();
            scene.come_online(who);
            scene
        }

        fn send(&mut self, event: Event<u32>) {
            self.tab.now += Duration::from_secs(1);
            let effects = self.jobs.handle(event, &self.tab);
            self.carry_out(effects);
        }

        fn edit(&mut self, edit: impl FnOnce(&mut Queue)) {
            let effects = self.jobs.edit(edit, &self.tab);
            self.carry_out(effects);
        }

        fn carry_out(&mut self, effects: Vec<Effect>) {
            for effect in effects {
                match effect {
                    Effect::Launch(launch) if self.unlaunchable.contains(&launch.entry) => {
                        self.send(Event::Launched(Err("no thread".into())));
                    }
                    Effect::Launch(launch) => {
                        self.launches.push(launch);
                        self.runs += 1;
                        self.send(Event::Launched(Ok(self.runs)));
                    }
                    Effect::Log(script, logged) => {
                        let what = match logged {
                            Logged::Started { place: None } => "started".to_owned(),
                            Logged::Started {
                                place: Some((at, of)),
                            } => format!("started {at} of {of}"),
                            Logged::Ended { outcome, .. } => format!("ended {outcome:?}"),
                            Logged::Watchdog { .. } => "watchdog".to_owned(),
                            other => format!("{other:?}"),
                        };
                        self.log.push(format!("{} {what}", script.display()));
                    }
                    effect => self.done.push(effect),
                }
            }
        }

        fn come_online(&mut self, who: &str) {
            self.send(Event::Identified(AccountId::of(who)));
            self.tab.online = true;
            self.send(Event::Online);
        }

        fn go_offline(&mut self) {
            self.tab.online = false;
            self.send(Event::Offline { lost: false });
        }

        fn lose_connection(&mut self) {
            self.tab.online = false;
            self.send(Event::Offline { lost: true });
        }

        fn run(&mut self, script: &str) {
            self.send(Event::Run(launch(script)));
        }

        fn queue(&mut self, scripts: &[&str]) {
            self.edit(|queue| {
                for script in scripts {
                    queue.add(script.into(), Values::new());
                }
                queue.play();
            });
        }

        fn end(&mut self, outcome: Outcome) {
            self.send(Event::RunEnded(outcome));
        }

        fn watchdog(&mut self, action: Action) {
            let run = self.jobs.status.watched.unwrap_or(self.tab.now);
            let fired = Fired {
                run,
                trigger: Trigger::Stalled,
                action,
                minutes: 15,
            };
            self.send(Event::Watchdog { fired, action });
        }

        fn checking(&self) -> EntryId {
            let asked = self.done.iter().rev().find_map(|effect| match effect {
                Effect::Check { id, .. } => Some(*id),
                _ => None,
            });
            asked.expect("the tab asked to check a script's inputs")
        }

        fn answer_check(&mut self, inputs: Option<Supplied>) {
            let id = self.checking();
            self.send(Event::Checked { id, inputs });
        }

        fn walk(&self) -> RetreatId {
            let moving = self.done.iter().rev().find_map(|effect| match effect {
                Effect::Retreat(walk) => Some(*walk),
                _ => None,
            });
            moving.expect("the tab asked to retreat")
        }

        fn walks(&self) -> usize {
            let walk = |effect: &&Effect| matches!(effect, Effect::Retreat(_));
            self.done.iter().filter(walk).count()
        }

        fn recalled(&self, walk: RetreatId) -> bool {
            self.done.contains(&Effect::Recall(walk))
        }

        fn answer(&mut self, walk: RetreatId) {
            self.send(Event::Retreated { walk, failed: None });
        }

        fn arrive(&mut self) {
            self.answer(self.walk());
        }

        fn shows(&self) -> Option<(&str, ScriptPhase)> {
            let shown = self.jobs.status.shown.as_ref()?;
            Some((shown.entry.to_str()?, shown.phase.clone()))
        }

        fn can_stop(&self) -> bool {
            self.jobs.status.can_stop
        }

        fn rows(&self) -> Vec<String> {
            let row = |entry: Entry| {
                let state = match entry.state {
                    State::Waiting => "waiting",
                    State::Underway(ScriptPhase::Held) => "held",
                    State::Underway(_) => "running",
                    State::Ended { .. } => "ended",
                };
                format!("{} {state}", entry.script.display())
            };
            self.jobs.entries().into_iter().map(row).collect()
        }
    }

    #[test]
    fn a_file_loaded_to_start_still_starts_when_the_list_plays_before_the_run_ends() {
        let mut tab = Scene::online("main");
        tab.run("a.ts");
        tab.send(load("b.ts", true));
        tab.queue(&["c.ts"]);
        tab.end(Outcome::Stopped);
        tab.answer_check(Some(given()));
        tab.end(Outcome::Completed);
        tab.end(Outcome::Completed);

        assert_eq!(
            tab.log,
            [
                "a.ts started",
                "a.ts ended Stopped",
                "b.ts started",
                "b.ts ended Completed",
                "c.ts started 1 of 1",
                "c.ts ended Completed",
            ]
        );
    }

    #[test]
    fn a_script_held_for_its_character_is_not_started_by_a_start_request() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.lose_connection();
        tab.end(Outcome::Stopped);

        tab.send(Event::Start { again: true });
        tab.run("hunt.ts");

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
        assert_eq!(tab.runs, 1);
    }

    #[test]
    fn a_run_that_ends_by_itself_while_a_restart_is_planned_does_not_restart() {
        for outcome in [Outcome::Completed, EXITED, Outcome::Killed(Limit::Turn)] {
            let mut tab = Scene::online("main");
            tab.run("hunt.ts");
            tab.watchdog(Action::Restart);
            tab.end(outcome.clone());

            assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&outcome))));
            assert_eq!(tab.runs, 1);
        }
    }

    #[test]
    fn stopping_a_start_that_asks_for_inputs_takes_the_question_away() {
        let mut tab = Scene::online("main");
        tab.send(load("hunt.ts", true));
        tab.answer_check(None);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Asking)));
        assert!(tab.can_stop());

        tab.send(Event::Stop);

        assert!(tab.done.contains(&Effect::Unask));
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Loaded)));
        assert!(!tab.can_stop());
        assert!(tab.log.is_empty());
        assert_eq!(tab.runs, 0);
    }

    #[test]
    fn closing_the_question_leaves_the_file_loaded_and_answering_it_runs_the_script() {
        let mut tab = Scene::online("main");
        tab.send(load("hunt.ts", true));
        tab.answer_check(None);
        tab.send(Event::Unasked("hunt.ts".into()));
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Loaded)));
        assert!(tab.log.is_empty());
        let ended = |effect: &Effect| matches!(effect, Effect::Ended { .. });
        assert!(!tab.done.iter().any(ended));

        tab.send(Event::Start { again: false });
        tab.answer_check(None);
        tab.run("hunt.ts");
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        assert_eq!(tab.log, ["hunt.ts started"]);
    }

    #[test]
    fn an_answer_to_an_earlier_check_does_not_start_the_file_loaded_since() {
        let mut tab = Scene::online("main");
        tab.send(load("old.ts", true));
        let earlier = tab.checking();
        tab.send(load("new.ts", true));

        tab.send(Event::Checked {
            id: earlier,
            inputs: Some(given()),
        });
        assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Starting)));
        assert!(tab.can_stop());
        assert_eq!(tab.runs, 0);

        tab.answer_check(Some(given()));
        assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_list_waiting_for_the_tab_to_come_online_can_be_stopped() {
        let mut tab = Scene::offline();
        tab.queue(&["hunt.ts"]);
        assert!(tab.can_stop());

        tab.send(Event::Stop);
        assert!(!tab.can_stop());
        tab.come_online("main");

        assert_eq!(tab.rows(), ["hunt.ts waiting"]);
        assert_eq!(tab.runs, 0);
    }

    #[test]
    fn a_run_the_watchdog_is_stopping_can_still_be_stopped_for_good() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.watchdog(Action::Restart);
        assert!(tab.can_stop());

        tab.send(Event::Stop);
        assert!(!tab.can_stop());
        tab.end(Outcome::Stopped);

        assert_eq!(
            tab.shows(),
            Some(("hunt.ts", ScriptPhase::ended(&Outcome::Stopped)))
        );
        assert_eq!(tab.runs, 1);
    }

    #[test]
    fn a_script_held_for_its_character_is_shown_over_the_next_in_the_list() {
        let mut tab = Scene::online("main");
        tab.queue(&["hunt.ts", "farm.ts"]);
        tab.lose_connection();
        tab.end(Outcome::Stopped);

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
        assert!(tab.can_stop());

        tab.come_online("main");
        assert_eq!(tab.rows(), ["hunt.ts running", "farm.ts waiting"]);
    }

    #[test]
    fn stopping_a_held_script_ends_it_and_nothing_restarts() {
        let mut tab = Scene::online("main");
        tab.queue(&["hunt.ts", "farm.ts"]);
        tab.lose_connection();
        tab.end(Outcome::Stopped);

        tab.send(Event::Stop);
        tab.come_online("main");

        assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
        assert_eq!(tab.runs, 1);
    }

    #[test]
    fn a_watchdog_fire_for_an_earlier_run_is_ignored() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        let fired = Fired {
            run: tab.tab.now - Duration::from_secs(60),
            trigger: Trigger::Stalled,
            action: Action::Restart,
            minutes: 15,
        };
        tab.send(Event::Watchdog {
            fired,
            action: Action::Restart,
        });

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_watchdog_fire_without_a_live_run_is_ignored() {
        let mut idle = Scene::online("main");
        idle.watchdog(Action::Restart);
        assert_eq!(idle.shows(), None);

        let mut starting = Scene::online("main");
        starting.tab.safe = true;
        starting.run("hunt.ts");
        starting.watchdog(Action::Restart);
        assert_eq!(starting.shows(), Some(("hunt.ts", ScriptPhase::Starting)));

        let mut stopping = Scene::online("main");
        stopping.run("hunt.ts");
        stopping.send(Event::Stop);
        stopping.watchdog(Action::Restart);
        stopping.end(Outcome::Stopped);
        assert_eq!(
            stopping.log,
            ["hunt.ts started", "hunt.ts ended Stopped"],
            "no watchdog line and no restart"
        );
    }

    #[test]
    fn a_watchdog_fire_is_ignored_while_the_tab_is_offline() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.go_offline();
        tab.watchdog(Action::Restart);

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_run_waiting_for_an_answer_needs_the_person_and_is_not_watched() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        assert!(tab.jobs.status.watched.is_some());

        tab.jobs.ask(true);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));
        assert_eq!(tab.jobs.status.watched, None);
    }

    #[test]
    fn a_watchdog_restart_starts_the_script_again_as_soon_as_the_run_ends() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.watchdog(Action::Restart);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));

        tab.end(Outcome::Stopped);

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        assert_eq!(
            tab.log,
            ["hunt.ts started", "hunt.ts watchdog", "hunt.ts started"]
        );
        assert_eq!(tab.launches[1], tab.launches[0]);
    }

    #[test]
    fn naming_the_character_of_a_run_the_watchdog_is_restarting_publishes_that_it_stays() {
        let mut tab = Scene::offline();
        tab.tab.online = true;
        tab.run("hunt.ts");
        tab.watchdog(Action::Restart);
        assert!(!tab.jobs.status.keeps);

        tab.send(Event::Identified(AccountId::of("main")));

        assert!(tab.jobs.status.keeps);
        assert_eq!(*tab.jobs.status, tab.jobs.fresh());
        tab.end(Outcome::Stopped);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_watchdog_relog_starts_the_script_again_only_after_the_tab_dropped_and_returned() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.watchdog(Action::Relogin);
        tab.end(Outcome::Stopped);
        assert!(tab.done.contains(&Effect::Relog));

        tab.send(Event::Online);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
        assert_eq!(tab.runs, 1);

        tab.go_offline();
        tab.come_online("main");
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        assert_eq!(tab.runs, 2);
    }

    #[test]
    fn a_script_stopped_by_a_lost_connection_starts_again_when_its_character_returns() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.lose_connection();
        tab.end(Outcome::Stopped);
        assert!(!tab.done.contains(&Effect::Relog));

        tab.come_online("main");

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        assert_eq!(
            tab.log,
            ["hunt.ts started", "hunt.ts Interrupted", "hunt.ts started"]
        );
    }

    #[test]
    fn a_held_script_ends_and_pauses_the_list_when_another_character_comes_online() {
        let mut tab = Scene::online("main");
        tab.queue(&["hunt.ts", "farm.ts"]);
        tab.lose_connection();
        tab.end(Outcome::Stopped);

        tab.come_online("alt");

        assert_eq!(
            tab.shows(),
            Some(("hunt.ts", ScriptPhase::ended(&Outcome::Stopped)))
        );
        assert_eq!(tab.log.last().unwrap(), "hunt.ts NotRestarted");
        assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
        assert!(!tab.jobs.status.playing);
        assert_eq!(tab.runs, 1);
    }

    #[test]
    fn a_run_stops_for_good_when_another_character_signs_in() {
        let mut tab = Scene::online("main");
        tab.queue(&["hunt.ts", "farm.ts"]);
        tab.go_offline();

        tab.come_online("alt");
        assert!(tab.done.contains(&Effect::Refuse));
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
        assert!(!tab.can_stop());

        tab.end(Outcome::Stopped);
        assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
        assert_eq!(tab.log.last().unwrap(), "hunt.ts ended Stopped");
        assert_eq!(tab.runs, 1);
    }

    #[test]
    fn a_list_played_for_one_character_does_not_start_for_another() {
        let mut tab = Scene::online("main");
        tab.go_offline();
        tab.queue(&["hunt.ts"]);
        tab.come_online("alt");

        assert_eq!(tab.shows(), None);
        assert!(!tab.jobs.status.playing);
        assert_eq!(tab.runs, 0);

        tab.go_offline();
        tab.edit(Queue::play);
        tab.come_online("alt");

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_script_listed_while_signing_in_starts_for_that_account_and_no_other() {
        for (who, runs) in [("main", 1), ("alt", 0)] {
            let mut tab = Scene::offline();
            tab.send(Event::SigningIn(AccountId::of("main")));
            tab.queue(&["hunt.ts"]);
            tab.come_online(who);

            assert_eq!(tab.runs, runs, "online as {who}");
        }
    }

    #[test]
    fn starting_again_reruns_the_inputs_the_run_had_and_starting_reads_the_saved_ones() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.end(Outcome::Completed);

        tab.send(Event::Start { again: true });
        assert_eq!(tab.launches[1], tab.launches[0]);
        tab.end(Outcome::Completed);

        tab.send(Event::Start { again: false });
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Starting)));
        assert_eq!(tab.runs, 2);
        tab.answer_check(Some(Supplied::StoreUnreadable));
        assert_eq!(tab.launches[2].inputs, Supplied::StoreUnreadable);
    }

    #[test]
    fn a_loaded_file_replaces_the_run_once_it_ends_and_starts_only_when_asked() {
        let mut tab = Scene::online("main");
        tab.run("old.ts");
        tab.send(load("new.ts", false));
        assert_eq!(tab.shows(), Some(("old.ts", ScriptPhase::Stopping)));
        assert_eq!(tab.jobs.upcoming(), Some(&PathBuf::from("new.ts")));
        assert!(!tab.can_stop());

        tab.end(Outcome::Stopped);
        assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Loaded)));
        assert_eq!(tab.runs, 1);

        tab.send(Event::Start { again: false });
        tab.answer_check(Some(given()));
        assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_tab_set_to_start_and_stop_safely_retreats_around_a_run() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Starting)));
        assert_eq!(tab.runs, 0);

        tab.arrive();
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));

        tab.end(Outcome::Completed);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
        assert!(tab.jobs.status.can_run);

        tab.arrive();
        assert_eq!(
            tab.shows(),
            Some(("hunt.ts", ScriptPhase::ended(&Outcome::Completed)))
        );
    }

    #[test]
    fn closing_a_queue_waits_for_the_run_then_for_one_retreat() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.queue(&["hunt.ts", "next.ts"]);
        let start = tab.walk();
        tab.arrive();

        tab.send(Event::Close);
        assert!(tab.done.contains(&Effect::Stop));
        assert_eq!(tab.walks(), 1);
        assert!(!tab.jobs.ready_to_close(&tab.tab));

        tab.end(Outcome::Stopped);
        tab.send(Event::Close);
        tab.answer(start);
        assert_eq!(tab.runs, 1);
        assert_eq!(tab.walks(), 2);
        assert!(!tab.jobs.ready_to_close(&tab.tab));

        tab.arrive();
        assert!(tab.jobs.ready_to_close(&tab.tab));
    }

    #[test]
    fn a_list_goes_from_one_entry_to_the_next_without_retreating_between() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.queue(&["a.ts", "b.ts"]);
        tab.arrive();

        tab.end(Outcome::Completed);
        assert_eq!(tab.shows(), Some(("b.ts", ScriptPhase::Running)));

        tab.end(Outcome::Completed);
        assert_eq!(tab.shows(), Some(("b.ts", ScriptPhase::Stopping)));
    }

    #[test]
    fn stopping_during_the_retreat_before_a_run_recalls_it() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        let walk = tab.walk();
        assert!(!tab.recalled(walk));

        tab.send(Event::Stop);

        assert!(tab.recalled(walk));
        let stopped = ScriptPhase::ended(&Outcome::Stopped);
        assert_eq!(tab.shows(), Some(("hunt.ts", stopped)));
    }

    #[test]
    fn an_answer_to_a_retreat_from_before_a_lost_connection_does_not_launch_the_restart() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        let earlier = tab.walk();
        tab.lose_connection();
        assert!(tab.recalled(earlier));
        tab.come_online("main");
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Starting)));

        tab.answer(earlier);
        assert_eq!(tab.runs, 0, "the restart waits for its own retreat");

        tab.arrive();
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn the_walk_after_a_run_goes_on_until_the_next_run_begins() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        tab.arrive();
        tab.end(Outcome::Completed);
        let walk = tab.walk();

        tab.send(load("farm.ts", true));
        tab.answer_check(None);
        assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Asking)));
        assert!(!tab.recalled(walk), "a question leaves the player walking");

        tab.run("farm.ts");
        assert!(tab.recalled(walk));
        assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Starting)));
    }

    fn no_thread() -> Outcome {
        Outcome::Failed {
            message: "no thread".into(),
            stack: None,
        }
    }

    #[test]
    fn the_player_walks_after_a_run_when_the_next_in_the_list_fails_to_launch() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.unlaunchable = vec!["broken.ts".into()];
        tab.queue(&["quick.ts", "broken.ts"]);
        tab.arrive();

        tab.end(Outcome::Completed);

        assert_eq!(tab.rows(), ["quick.ts ended", "broken.ts ended"]);
        assert_eq!(tab.walks(), 2, "one before quick.ts and one after it");
        assert_eq!(tab.shows(), Some(("broken.ts", ScriptPhase::Stopping)));

        let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
        tab.send(Event::Retreated { walk, failed });
        let last = tab.log.last().map(String::as_str);
        assert_eq!(last, Some(r#"quick.ts RetreatFailed("no way out")"#));
        let failed = no_thread();
        assert_eq!(
            tab.shows(),
            Some(("broken.ts", ScriptPhase::ended(&failed)))
        );
    }

    #[test]
    fn the_entry_behind_one_that_fails_to_launch_starts_after_a_walk_of_its_own() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.unlaunchable = vec!["broken.ts".into()];
        tab.queue(&["quick.ts", "broken.ts", "hunt.ts"]);
        tab.arrive();

        tab.end(Outcome::Completed);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Starting)));
        assert_eq!((tab.walks(), tab.runs), (2, 1));

        tab.arrive();
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        assert_eq!((tab.walks(), tab.runs), (2, 2));
    }

    #[test]
    fn a_start_that_fails_to_launch_after_its_own_walk_is_not_followed_by_another() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.unlaunchable = vec!["broken.ts".into()];
        tab.run("broken.ts");

        tab.arrive();

        let failed = no_thread();
        assert_eq!(
            tab.shows(),
            Some(("broken.ts", ScriptPhase::ended(&failed)))
        );
        assert_eq!(tab.walks(), 1);
    }

    #[test]
    fn a_walk_that_fails_before_a_run_is_logged_for_that_run_and_the_run_launches() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");

        let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
        tab.send(Event::Retreated { walk, failed });

        let failed = r#"hunt.ts RetreatFailed("no way out")"#;
        assert_eq!(tab.log, ["hunt.ts started", failed]);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    }

    #[test]
    fn a_walk_that_fails_is_logged_for_the_script_it_followed() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        tab.arrive();
        tab.end(Outcome::Completed);
        tab.send(load("farm.ts", false));

        let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
        tab.send(Event::Retreated { walk, failed });

        let last = tab.log.last().map(String::as_str);
        assert_eq!(last, Some(r#"hunt.ts RetreatFailed("no way out")"#));
    }

    #[test]
    fn a_start_that_has_not_begun_keeps_what_the_file_showed_before_it() {
        const KILLED: Outcome = Outcome::Killed(Limit::Turn);
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.end(KILLED);
        let killed = tab.jobs.status.shown.clone();
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&KILLED))));

        tab.send(Event::Start { again: false });
        tab.answer_check(None);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Asking)));
        assert_eq!(tab.jobs.status.left, killed);

        tab.send(Event::Stop);
        assert_eq!(tab.jobs.status.shown, killed);
        assert_eq!(tab.jobs.status.left, killed);

        tab.send(load("farm.ts", true));
        assert_eq!(tab.jobs.status.left, None);
        tab.answer_check(Some(given()));
        assert_eq!(
            tab.jobs.status.left,
            cut_short("farm.ts"),
            "the run has begun"
        );
    }

    #[test]
    fn a_run_that_ended_has_settled_before_the_walk_after_it_arrives() {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.run("hunt.ts");
        tab.arrive();
        assert_eq!(
            tab.jobs.status.left,
            cut_short("hunt.ts"),
            "the run is live"
        );

        tab.end(Outcome::Completed);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
        let completed = tab.jobs.status.shown.clone().map(|walking| Shown {
            phase: ScriptPhase::Finished,
            ..walking
        });
        assert_eq!(tab.jobs.status.left, completed);

        tab.arrive();
        assert_eq!(tab.jobs.status.shown, completed);
        assert_eq!(tab.jobs.status.left, completed);
    }

    #[test]
    fn a_file_loaded_to_start_keeps_the_result_it_showed_if_the_start_never_begins() {
        const KILLED: Outcome = Outcome::Killed(Limit::Turn);
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.end(KILLED);
        let killed = tab.jobs.status.shown.clone();
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&KILLED))));

        tab.send(load("hunt.ts", true));
        tab.answer_check(None);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Asking)));
        tab.send(Event::Unasked("hunt.ts".into()));
        assert_eq!(tab.jobs.status.shown, killed);

        tab.send(load("hunt.ts", true));
        tab.send(load("hunt.ts", true));
        tab.send(Event::Stop);
        assert_eq!(tab.jobs.status.shown, killed);

        tab.send(load("farm.ts", true));
        tab.send(Event::Stop);
        assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Loaded)));
    }

    #[test]
    fn a_run_replaced_by_its_own_file_keeps_how_it_ended_if_the_start_never_begins() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.send(load("hunt.ts", true));
        tab.end(Outcome::Completed);
        tab.answer_check(None);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Asking)));

        tab.send(Event::Stop);

        let completed = ScriptPhase::ended(&Outcome::Completed);
        assert_eq!(tab.shows(), Some(("hunt.ts", completed)));
    }

    #[test]
    fn a_script_that_logs_out_or_closes_its_tab_is_not_followed_by_a_retreat_or_the_list() {
        for (logout, close_tab) in [(true, false), (false, true)] {
            let mut tab = Scene::online("main");
            tab.tab.safe = true;
            tab.queue(&["a.ts", "b.ts"]);
            tab.arrive();
            let before = tab.done.len();

            tab.end(Outcome::Exited { logout, close_tab });

            assert_eq!(tab.rows(), ["a.ts ended", "b.ts waiting"]);
            assert!(!tab.jobs.status.playing);
            let retreated = |effect: &Effect| matches!(effect, Effect::Retreat(_));
            assert!(!tab.done[before..].iter().any(retreated));
            assert_eq!(tab.runs, 1);
        }
    }

    #[test]
    fn a_list_runs_its_entries_in_order_and_keeps_how_each_ended() {
        let mut tab = Scene::online("main");
        tab.queue(&["a.ts", "b.ts", "c.ts"]);
        tab.end(Outcome::Completed);
        assert_eq!(tab.rows(), ["a.ts ended", "b.ts running", "c.ts waiting"]);

        tab.end(Outcome::Killed(Limit::Turn));
        tab.end(Outcome::Completed);

        assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts ended"]);
        assert!(!tab.jobs.status.playing);
        assert_eq!(
            tab.log,
            [
                "a.ts started 1 of 3",
                "a.ts ended Completed",
                "b.ts started 2 of 3",
                "b.ts ended Killed(Turn)",
                "c.ts started 3 of 3",
                "c.ts ended Completed",
            ]
        );
    }

    #[test]
    fn an_entry_without_inputs_holds_the_list_until_it_gets_them() {
        let mut tab = Scene::online("main");
        let mut first = None;
        tab.edit(|queue| {
            first = Some(queue.add("a.ts".into(), Values::new()));
            queue.add("b.ts".into(), Values::new());
        });
        let first = first.unwrap();

        tab.edit(|queue| {
            queue.set_values(first, None);
            queue.play();
        });
        assert_eq!(tab.runs, 0);
        assert!(tab.jobs.status.playing);

        tab.edit(|queue| queue.set_values(first, Some(Values::new())));
        assert_eq!(tab.rows(), ["a.ts running", "b.ts waiting"]);
    }

    #[test]
    fn skipping_goes_on_with_the_list_and_stopping_pauses_it() {
        let mut tab = Scene::online("main");
        tab.queue(&["a.ts", "b.ts", "c.ts"]);

        tab.send(Event::Skip);
        tab.end(Outcome::Stopped);
        assert_eq!(tab.rows(), ["a.ts ended", "b.ts running", "c.ts waiting"]);

        tab.send(Event::Stop);
        tab.end(Outcome::Stopped);
        assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts waiting"]);
        assert_eq!(tab.runs, 2);

        tab.edit(Queue::play);
        assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts running"]);
    }

    #[test]
    fn two_entries_for_one_script_each_run_with_the_values_they_hold_when_they_start() {
        let kills = |kills: u64| -> Values {
            let values = serde_json::json!({ "kills": kills });
            values.as_object().unwrap().clone()
        };
        let mut tab = Scene::online("main");
        let mut second = None;
        tab.edit(|queue| {
            queue.add("hunt.ts".into(), kills(1));
            second = Some(queue.add("hunt.ts".into(), kills(2)));
            queue.play();
        });
        assert_eq!(tab.jobs.status.waiting, 1, "the running entry isn't ahead");

        tab.edit(|queue| queue.set_values(second.unwrap(), Some(kills(3))));
        tab.end(Outcome::Completed);

        let ran: Vec<_> = tab.launches.iter().map(|launch| &launch.inputs).collect();
        assert_eq!(
            ran,
            [&Supplied::Values(kills(1)), &Supplied::Values(kills(3))]
        );
        assert_eq!(tab.jobs.status.waiting, 0);
    }

    #[test]
    fn entries_in_different_tabs_never_share_an_id() {
        let (mut one, mut other) = (Queue::default(), Queue::default());
        assert_ne!(
            one.add("hunt.ts".into(), Values::new()),
            other.add("hunt.ts".into(), Values::new())
        );
    }

    fn kills(count: u32) -> Values {
        let mut values = Values::new();
        values.insert("kills".into(), count.into());
        values
    }

    fn asked(script: &str, count: u32, replace: bool) -> Asked {
        Asked {
            claim: None,
            script: script.into(),
            values: kills(count),
            replace,
        }
    }

    fn waiting(queue: &Queue) -> Vec<(&str, Option<Values>)> {
        let listed = |job: &Job| match &job.inputs {
            Inputs::Listed(values) => values.clone(),
            Inputs::Saved | Inputs::Given(_) => None,
        };
        queue
            .waiting
            .iter()
            .map(|job| (job.script.to_str().unwrap(), listed(job)))
            .collect()
    }

    #[test]
    fn setup_job_during_manual_preflight_joins_only_matching_inputs() {
        use crate::ruffle_view::requests::Receipt;
        for supplied in [5, 6] {
            let mut tab = Scene::online("main");
            tab.send(load("hunt.ts", true));
            let (receipt, claim) = Receipt::new();
            let effects = tab.jobs.enqueue(
                Asked {
                    claim: Some(claim),
                    ..asked("hunt.ts", 5, false)
                },
                &tab.tab,
            );
            tab.carry_out(effects);
            tab.answer_check(Some(Supplied::Values(kills(supplied))));
            tab.end(Outcome::Completed);
            assert_eq!(tab.runs, if supplied == 5 { 1 } else { 2 });
            assert_eq!(
                matches!(receipt.progress(), Progress::Finished(_)),
                supplied == 5
            );
        }
    }

    #[test]
    fn setup_job_promoted_to_the_front_keeps_existing_requests() {
        use crate::ruffle_view::requests::Receipt;
        for carried in [false, true] {
            for manual in [false, true] {
                let (first, earlier) = Receipt::new();
                let (second, later) = Receipt::new();
                let mut queue = Queue::default();
                queue.ask(asked("other.ts", 1, false));
                queue.ask(Asked {
                    claim: (!manual).then_some(earlier),
                    ..asked("hunt.ts", 3, false)
                });
                let replace = Asked {
                    claim: Some(later),
                    ..asked("hunt.ts", 3, true)
                };
                if carried {
                    let mut launch = Queue::default();
                    launch.ask(replace);
                    queue.take(launch);
                } else {
                    queue.ask(replace);
                }
                queue.withdraw(second.target().cancel().unwrap());
                assert_eq!(
                    waiting(&queue),
                    [("hunt.ts", Some(kills(3))), ("other.ts", Some(kills(1)))]
                );
                if !manual {
                    queue.withdraw(first.target().cancel().unwrap());
                    assert_eq!(waiting(&queue), [("other.ts", Some(kills(1)))]);
                }
            }
        }
    }

    #[test]
    fn setup_job_joining_an_unnamed_manual_run_only_finishes_for_the_right_account() {
        for who in ["main", "alt"] {
            let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
            let mut tab = Scene::offline();
            tab.send(Event::SigningIn(AccountId::of("main")));
            tab.run("hunt.ts");
            let request = Asked {
                claim: Some(claim),
                values: Values::new(),
                ..asked("hunt.ts", 1, false)
            };
            assert!(tab.jobs.enqueue(request, &tab.tab).is_empty());
            tab.come_online(who);
            assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
            tab.end(Outcome::Completed);
            assert_eq!(tab.runs, 1);
            assert_eq!(
                matches!(receipt.progress(), Progress::Finished(_)),
                who == "main"
            );
        }
    }

    #[test]
    fn setup_job_adopted_over_another_characters_held_run_stays_queued() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut tab = Scene::online("alt");
        tab.run("hunt.ts");
        tab.lose_connection();
        tab.end(Outcome::Stopped);

        let mut pending = Queue::default();
        pending.ask(Asked {
            claim: Some(claim),
            ..asked("hunt.ts", 1, false)
        });
        tab.send(Event::Identified(AccountId::of("main")));
        tab.send(Event::SigningIn(AccountId::of("main")));
        let effects = tab.jobs.take(pending, &tab.tab);
        tab.carry_out(effects);
        tab.tab.online = true;
        tab.send(Event::Online);
        assert_eq!(tab.rows(), ["hunt.ts waiting"]);
        assert!(matches!(receipt.progress(), Progress::Paused(_)));

        tab.edit(Queue::play);
        tab.end(Outcome::Completed);
        assert!(matches!(receipt.progress(), Progress::Finished(_)));
    }

    #[test]
    fn setup_job_returned_from_a_paused_tab_can_be_stopped_in_a_playing_queue() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut tab = Scene::offline();
        tab.send(Event::SigningIn(AccountId::of("main")));
        tab.edit(|queue| {
            queue.ask(Asked {
                claim: Some(claim),
                ..asked("hunt.ts", 1, false)
            })
        });
        tab.send(Event::Stop);
        tab.come_online("alt");
        let Some(Effect::Return {
            asked: returned, ..
        }) = tab.done.pop()
        else {
            panic!("the job should return to the original account");
        };
        let mut pending = Queue::default();
        pending.ask(asked("other.ts", 1, false));
        pending.take(returned);
        assert!(pending.withdraw(receipt.target().cancel().unwrap()));
        assert_eq!(waiting(&pending), [("other.ts", Some(kills(1)))]);
    }

    #[test]
    fn setup_job_returning_a_replacement_joins_the_new_tabs_matching_run() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut first = Scene::offline();
        first.send(Event::SigningIn(AccountId::of("main")));
        first.edit(|queue| {
            queue.ask(Asked {
                claim: Some(claim),
                values: Values::new(),
                ..asked("hunt.ts", 1, true)
            })
        });
        first.come_online("alt");
        let Some(Effect::Return { account, asked }) = first.done.pop() else {
            panic!("the job should return to the original account");
        };
        assert_eq!(account, AccountId::of("main"));
        let mut next = Scene::online("main");
        next.run("hunt.ts");
        assert!(next.jobs.take(asked, &next.tab).is_empty());
        next.end(Outcome::Completed);
        assert_eq!(next.runs, 1);
        assert!(matches!(receipt.progress(), Progress::Finished(_)));
    }

    #[test]
    fn setup_job_restoring_a_failure_after_switching_accounts_drops_its_claims() {
        for asking in [false, true] {
            let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
            let mut tab = Scene::online("main");
            tab.edit(|queue| {
                queue.ask(Asked {
                    claim: Some(claim),
                    ..asked("hunt.ts", 1, false)
                })
            });
            tab.end(Outcome::Killed(Limit::Turn));
            tab.send(Event::Start { again: false });
            if asking {
                tab.answer_check(None);
            }
            tab.come_online("alt");
            assert!(tab.jobs.status.can_retry);
            tab.send(Event::Start { again: true });
            tab.end(Outcome::Completed);
            assert_eq!(receipt.progress(), Progress::Inactive);
        }
    }

    #[test]
    fn setup_job_retry_expires_old_confirmations_and_stays_with_its_account() {
        for who in ["main", "alt"] {
            let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
            let mut tab = Scene::online("main");
            tab.edit(|queue| {
                queue.ask(Asked {
                    claim: Some(claim),
                    ..asked("hunt.ts", 1, false)
                });
            });
            let stale = receipt.target();
            tab.end(Outcome::Killed(Limit::Turn));
            tab.come_online(who);
            tab.send(Event::Start { again: true });
            assert_eq!(stale.cancel(), None);
            assert_eq!(tab.runs, 2);
            if who == "main" {
                let id = receipt.target().cancel().unwrap();
                assert_eq!(tab.jobs.withdraw(id, &tab.tab), [Effect::Stop]);
            } else {
                assert_eq!(receipt.target().cancel(), None);
                tab.end(Outcome::Completed);
                assert_eq!(receipt.progress(), Progress::Inactive);
            }
        }
    }

    #[test]
    fn setup_job_stopped_offline_only_resumes_work_still_queued_at_stop() {
        use crate::ruffle_view::requests::Receipt;

        for (queued, withdrawn) in [(false, false), (true, false), (true, true)] {
            let (first, current) = Receipt::new();
            let (second, next) = Receipt::new();
            let mut tab = Scene::online("main");
            tab.edit(|queue| {
                queue.ask(Asked {
                    claim: Some(current),
                    ..asked("first.ts", 1, false)
                });
                if queued {
                    queue.ask(Asked {
                        claim: Some(next),
                        ..asked("second.ts", 1, false)
                    });
                }
            });
            tab.lose_connection();
            let id = first.target().cancel().unwrap();
            tab.jobs.withdraw(id, &tab.tab);
            if withdrawn {
                let id = second.target().cancel().unwrap();
                tab.jobs.withdraw(id, &tab.tab);
            }
            tab.end(Outcome::Stopped);
            tab.edit(|queue| {
                queue.add("manual.ts".into(), Values::new());
            });
            tab.come_online("main");
            if queued && !withdrawn {
                assert_eq!(
                    tab.rows(),
                    ["first.ts ended", "second.ts running", "manual.ts waiting"]
                );
            } else {
                assert_eq!(tab.rows(), ["first.ts ended", "manual.ts waiting"]);
            }
        }
    }

    #[test]
    fn setup_job_withdrawing_the_last_waiter_keeps_the_running_list_playing() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut tab = Scene::offline();
        tab.edit(|queue| {
            queue.ask(asked("first.ts", 1, false));
            queue.ask(Asked {
                claim: Some(claim),
                ..asked("second.ts", 1, false)
            });
        });
        tab.come_online("main");
        let id = receipt.target().cancel().unwrap();
        assert!(tab.jobs.withdraw(id, &tab.tab).is_empty());
        assert!(tab.jobs.status.can_skip);
        tab.edit(|queue| {
            queue.add("third.ts".into(), Values::new());
        });
        tab.end(Outcome::Completed);
        assert_eq!(tab.rows(), ["first.ts ended", "third.ts running"]);
    }

    #[test]
    fn stopping_one_running_setup_advances_to_the_next_job() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut tab = Scene::online("main");
        tab.edit(|queue| {
            queue.ask(Asked {
                claim: Some(claim),
                ..asked("first.ts", 1, false)
            });
            queue.ask(asked("next.ts", 1, false));
        });
        let id = receipt.target().cancel().unwrap();
        let effects = tab.jobs.withdraw(id, &tab.tab);
        assert_eq!(effects, [Effect::Stop]);
        tab.end(Outcome::Stopped);
        assert_eq!(tab.rows(), ["first.ts ended", "next.ts running"]);
    }

    #[test]
    fn a_launch_merging_into_a_manual_entry_cannot_cancel_it_or_claim_its_later_completion() {
        let (receipt, claim) = crate::ruffle_view::requests::Receipt::new();
        let mut tab = Scene::offline();
        let mut launch = Queue::default();
        launch.ask(Asked {
            claim: Some(claim),
            ..asked("same.ts", 1, false)
        });
        tab.edit(|queue| {
            queue.add("same.ts".into(), kills(2));
            queue.take(launch);
        });
        let id = receipt.target().cancel().unwrap();
        assert!(tab.jobs.withdraw(id, &tab.tab).is_empty());
        tab.come_online("main");
        assert_eq!(tab.rows(), ["same.ts running"]);
        tab.end(Outcome::Completed);
        assert_eq!(receipt.progress(), Progress::Inactive);
    }

    #[test]
    fn only_equal_inputs_merge_and_a_replacing_ask_runs_first() {
        let mut queue = Queue::default();
        queue.ask(asked("a.ts", 1, false));
        queue.ask(asked("b.ts", 1, false));
        queue.ask(asked("a.ts", 2, false));
        queue.ask(asked("a.ts", 2, false));
        assert_eq!(
            waiting(&queue),
            [
                ("a.ts", Some(kills(1))),
                ("b.ts", Some(kills(1))),
                ("a.ts", Some(kills(2)))
            ]
        );

        queue.ask(asked("b.ts", 2, true));
        queue.ask(asked("c.ts", 1, true));
        queue.ask(asked("c.ts", 3, true));
        assert_eq!(
            waiting(&queue),
            [
                ("c.ts", Some(kills(3))),
                ("c.ts", Some(kills(1))),
                ("b.ts", Some(kills(2))),
                ("a.ts", Some(kills(1))),
                ("b.ts", Some(kills(1))),
                ("a.ts", Some(kills(2)))
            ]
        );
        assert!(queue.playing);
    }

    #[test]
    fn a_list_takes_another_lists_scripts_after_its_own_and_plays() {
        let mut queue = Queue::default();
        queue.ask(asked("a.ts", 1, false));
        queue.pause();
        let mut other = Queue::default();
        other.ask(asked("b.ts", 1, false));
        other.ask(asked("a.ts", 2, false));

        queue.take(other);

        assert_eq!(
            waiting(&queue),
            [
                ("a.ts", Some(kills(1))),
                ("b.ts", Some(kills(1))),
                ("a.ts", Some(kills(2)))
            ]
        );
        assert!(queue.playing);
    }

    #[test]
    fn a_list_takes_a_replacing_ask_ahead_of_its_own_scripts() {
        let mut queue = Queue::default();
        queue.add("own.ts".into(), kills(1));
        queue.add("farm.ts".into(), kills(1));
        let mut carried = Queue::default();
        carried.ask(asked("hunt.ts", 2, false));
        carried.ask(asked("farm.ts", 3, true));

        queue.take(carried);

        assert_eq!(
            waiting(&queue),
            [
                ("farm.ts", Some(kills(3))),
                ("own.ts", Some(kills(1))),
                ("farm.ts", Some(kills(1))),
                ("hunt.ts", Some(kills(2)))
            ]
        );
    }

    #[test]
    fn scripts_asked_for_an_account_leave_with_it_and_the_tabs_own_stay_paused() {
        let mut tab = Scene::offline();
        tab.send(Event::SigningIn(AccountId::of("main")));
        tab.edit(|queue| {
            queue.add("own.ts".into(), kills(1));
        });
        tab.edit(|queue| queue.ask(asked("hunt.ts", 2, false)));
        let mut carried = Queue::default();
        carried.ask(asked("farm.ts", 3, false));
        tab.edit(|queue| queue.take(carried));

        tab.send(Event::Identified(AccountId::of("main")));
        assert_eq!(tab.done, []);
        assert_eq!(tab.jobs.queue.waiting.len(), 3);

        tab.come_online("alt");

        let [Effect::Return { account, asked }] = &tab.done[..] else {
            panic!("the tab did {:?}", tab.done);
        };
        assert_eq!(*account, AccountId::of("main"));
        assert_eq!(
            waiting(asked),
            [("hunt.ts", Some(kills(2))), ("farm.ts", Some(kills(3)))]
        );
        assert_eq!(waiting(&tab.jobs.queue), [("own.ts", Some(kills(1)))]);
        assert!(!tab.jobs.queue.playing);
        assert_eq!(tab.runs, 0);
        assert_eq!(*tab.jobs.status, tab.jobs.fresh());
    }

    #[test]
    fn a_script_the_tab_already_lists_leaves_with_the_account_it_is_then_asked_for() {
        let mut tab = Scene::offline();
        tab.send(Event::SigningIn(AccountId::of("main")));
        tab.edit(|queue| {
            queue.add("farm.ts".into(), kills(1));
            queue.add("hunt.ts".into(), kills(1));
            queue.add("own.ts".into(), kills(1));
        });
        tab.edit(|queue| queue.ask(asked("farm.ts", 1, false)));
        let mut carried = Queue::default();
        carried.ask(asked("hunt.ts", 1, false));
        tab.edit(|queue| queue.take(carried));

        tab.come_online("alt");

        let [Effect::Return { asked, .. }] = &tab.done[..] else {
            panic!("the tab did {:?}", tab.done);
        };
        assert_eq!(
            waiting(asked),
            [("farm.ts", Some(kills(1))), ("hunt.ts", Some(kills(1)))]
        );
        assert_eq!(waiting(&tab.jobs.queue), [("own.ts", Some(kills(1)))]);
    }

    #[test]
    fn a_script_asked_to_replace_runs_before_the_ones_already_waiting() {
        let mut tab = Scene::online("main");
        tab.queue(&["a.ts", "b.ts"]);
        tab.edit(|queue| queue.ask(asked("first.ts", 1, true)));

        tab.end(Outcome::Completed);

        assert_eq!(
            tab.rows(),
            ["a.ts ended", "first.ts running", "b.ts waiting"]
        );
    }

    #[test]
    fn editing_the_list_leaves_the_entry_that_runs_alone() {
        let mut tab = Scene::online("main");
        tab.queue(&["a.ts", "b.ts", "c.ts", "d.ts"]);
        tab.end(Outcome::Completed);
        let ids: Vec<EntryId> = tab.jobs.entries().iter().map(|entry| entry.id).collect();

        tab.edit(|queue| queue.move_entry(ids[3], ids[2]));
        tab.edit(|queue| queue.move_entry(ids[1], ids[3]));
        assert_eq!(
            tab.rows(),
            ["a.ts ended", "b.ts running", "d.ts waiting", "c.ts waiting"]
        );

        tab.edit(|queue| queue.remove(ids[1]));
        tab.edit(|queue| queue.remove(ids[2]));
        tab.edit(Queue::clear_finished);
        assert_eq!(tab.rows(), ["b.ts running", "d.ts waiting"]);

        tab.edit(Queue::clear);
        assert_eq!(tab.rows(), ["b.ts running"]);
    }

    #[test]
    fn a_script_run_by_hand_is_not_a_row_in_the_list() {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        assert!(tab.rows().is_empty());

        tab.end(Outcome::Completed);
        assert!(tab.rows().is_empty());
        assert!(tab.jobs.status.can_run);
    }

    const HAPPENINGS: usize = 40;
    const SCRIPTS: [&str; 3] = ["a.ts", "b.ts", "c.ts"];
    const CHARACTERS: [&str; 2] = ["main", "alt"];

    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = self.0;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (mixed ^ (mixed >> 31)) % sides
        }

        fn chance(&mut self, times: u64, of: u64) -> bool {
            self.roll(of) < times
        }

        fn script(&mut self) -> PathBuf {
            SCRIPTS[self.roll(SCRIPTS.len() as u64) as usize].into()
        }

        fn character(&mut self) -> AccountId {
            AccountId::of(CHARACTERS[self.roll(CHARACTERS.len() as u64) as usize])
        }

        fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
            (!from.is_empty()).then(|| from[self.roll(from.len() as u64) as usize])
        }

        fn recent<T: Copy>(&mut self, from: &[T]) -> Option<T> {
            if self.chance(3, 4) {
                from.last().copied()
            } else {
                self.pick(from)
            }
        }

        fn outcome(&mut self, asked_to_stop: bool) -> Outcome {
            if self.chance(if asked_to_stop { 6 } else { 1 }, 8) {
                return Outcome::Stopped;
            }
            match self.roll(6) {
                0 | 1 => Outcome::Completed,
                2 => Outcome::Failed {
                    message: "boom".into(),
                    stack: None,
                },
                3 => Outcome::Killed(Limit::Turn),
                exit => Outcome::Exited {
                    logout: exit == 4,
                    close_tab: self.chance(1, 4),
                },
            }
        }
    }

    fn given() -> Supplied {
        Supplied::Values(Values::new())
    }

    struct Walk {
        id: RetreatId,
        script: PathBuf,
        follows_a_run: bool,
    }

    struct LastRun {
        outcome: Outcome,
        at: Instant,
        inputs: Option<Supplied>,
    }

    struct World {
        jobs: Jobs<u32>,
        tab: Tab,
        steps: u64,
        dice: Dice,
        expected: Option<AccountId>,
        runs: u32,
        live: Vec<PathBuf>,
        ran: Option<PathBuf>,
        unlaunched: bool,
        ending: Option<Outcome>,
        launched: HashSet<EntryId>,
        bound: HashMap<EntryId, AccountId>,
        checks: Vec<EntryId>,
        retreats: Vec<RetreatId>,
        walks: Vec<Walk>,
        started: Option<PathBuf>,
        blocked: Vec<(PathBuf, String)>,
        asked: Option<PathBuf>,
        relogging: bool,
        did: u64,
        accepted: HashSet<EntryId>,
        began: HashSet<EntryId>,
        ended: HashMap<EntryId, u32>,
        removed: HashSet<EntryId>,
        showed: Option<(PathBuf, Option<LastRun>)>,
        supplied: u64,
        inputs: HashMap<EntryId, Supplied>,
        offered: Option<Supplied>,
        replacing: Option<(PathBuf, bool)>,
        waiting: Vec<EntryId>,
        halted: bool,
        list_halted: Option<&'static str>,
        asked_for: HashMap<EntryId, Option<AccountId>>,
        reached: BTreeMap<&'static str, u64>,
        trail: Option<Vec<String>>,
        fault: Option<String>,
    }

    impl World {
        fn new(seed: u64, trace: bool) -> Self {
            let mut world = Self {
                jobs: Jobs::default(),
                tab: Tab {
                    now: Instant::now(),
                    online: false,
                    safe: seed.is_multiple_of(2),
                },
                steps: 0,
                dice: Dice(seed),
                expected: None,
                runs: 0,
                live: Vec::new(),
                ran: None,
                unlaunched: false,
                ending: None,
                launched: HashSet::new(),
                bound: HashMap::new(),
                checks: Vec::new(),
                retreats: Vec::new(),
                walks: Vec::new(),
                started: None,
                blocked: Vec::new(),
                asked: None,
                relogging: false,
                did: 0,
                accepted: HashSet::new(),
                began: HashSet::new(),
                ended: HashMap::new(),
                removed: HashSet::new(),
                showed: None,
                supplied: 0,
                inputs: HashMap::new(),
                offered: None,
                replacing: None,
                waiting: Vec::new(),
                halted: false,
                list_halted: None,
                asked_for: HashMap::new(),
                reached: BTreeMap::new(),
                trail: trace.then(Vec::new),
                fault: None,
            };
            if seed % 4 < 2 {
                world.come_online();
            }
            world
        }

        fn fail(&mut self, why: impl Into<String>) {
            self.fault.get_or_insert(why.into());
        }

        fn reach(&mut self, what: &'static str) {
            *self.reached.entry(what).or_default() += 1;
        }

        fn who(&self) -> Option<&AccountId> {
            self.expected.as_ref().filter(|_| self.tab.online)
        }

        fn end_with(&mut self, outcome: Outcome, event: Event<u32>) {
            self.ending = Some(outcome);
            self.send(event);
            self.ending = None;
        }

        fn send(&mut self, event: Event<u32>) {
            let who = format!("{:?}", self.who());
            if let Some(trail) = &mut self.trail {
                trail.push(format!("{event:?} as {who}"));
            }
            let ran = matches!(event, Event::RunEnded(_)) && self.ran.is_some();
            let effects = self.jobs.handle(event, &self.tab);
            self.published();
            self.carry_out(effects, ran);
        }

        fn published(&mut self) {
            let fresh = self.jobs.fresh();
            if *self.jobs.status != fresh {
                let stored = self.jobs.status.clone();
                self.fail(format!(
                    "the tab publishes {stored:?} and a status built now is {fresh:?}"
                ));
            }
        }

        fn edit(&mut self, what: &str, edit: impl FnOnce(&mut Queue)) {
            let effects = self.edited(what, edit);
            self.carry_out(effects, false);
        }

        fn edited(&mut self, what: &str, edit: impl FnOnce(&mut Queue)) -> Vec<Effect> {
            let who = format!("{:?}", self.who());
            if let Some(trail) = &mut self.trail {
                trail.push(format!("{what} as {who}"));
            }
            let effects = self.jobs.edit(edit, &self.tab);
            self.published();
            effects
        }

        fn add(&mut self, what: &str, add: impl FnOnce(&mut Queue, Values) -> EntryId) {
            let (values, mut added) = (self.values(), None);
            let effects = self.edited(what, |queue| added = Some(add(queue, values.clone())));
            self.accepted.extend(added);
            let listed = added.map(|id| (id, Supplied::Values(values)));
            self.inputs.extend(listed);
            self.carry_out(effects, false);
        }

        fn carry_out(&mut self, effects: Vec<Effect>, ran: bool) {
            let any = |wanted: fn(&Effect) -> bool| effects.iter().any(wanted);
            let begins = any(|effect| matches!(effect, Effect::Log(_, Logged::Started { .. })));
            let ends = any(|effect| matches!(effect, Effect::Ended { .. }));
            let walks = any(|effect| matches!(effect, Effect::Retreat(_)));
            if walks && !self.tab.safe {
                self.fail("retreated on a tab not set to");
            }
            if begins && !(ran && ends) && !walks && self.tab.safe {
                self.fail("a job began on a tab set to retreat and the player did not walk first");
            }
            for effect in effects {
                if let Some(trail) = &mut self.trail {
                    trail.push(format!("    {effect:?}"));
                }
                self.did += 1;
                match effect {
                    Effect::Check { id, .. } => {
                        self.started("a check");
                        self.accepted.insert(id);
                        self.checks.push(id);
                    }
                    Effect::Log(script, Logged::Started { .. }) => {
                        self.started("a start");
                        let began = self.started_job();
                        self.accepted.extend(began);
                        self.began.extend(began);
                        self.started = Some(script);
                        if let (Some(id), Some(inputs)) = (began, self.offered.take()) {
                            self.inputs.entry(id).or_insert(inputs);
                        }
                    }
                    Effect::Log(_, Logged::NotRestarted) => self.reach("restart refused"),
                    Effect::Log(script, Logged::RetreatFailed(error)) => {
                        self.blocked.push((script, error));
                    }
                    Effect::Log(script, Logged::Ended { outcome, .. }) => {
                        let expected = self.ending.as_ref().unwrap_or(&Outcome::Stopped);
                        if outcome != *expected {
                            let script = script.display();
                            let fault = format!(
                                "the log says {script} ended {outcome:?} on an event that ends it \
                                 {expected:?}"
                            );
                            self.fail(fault);
                        }
                    }
                    Effect::Retreat(id) => {
                        self.retreats.push(id);
                        let script = if begins { &self.started } else { &self.ran };
                        let script = script.clone();
                        if script.is_none() {
                            self.fail("the player set off after a run and none had just ended");
                        }
                        self.walks.push(Walk {
                            id,
                            script: script.unwrap_or_default(),
                            follows_a_run: !begins,
                        });
                    }
                    Effect::Recall(walk) => {
                        self.reach("walk recalled");
                        match self.take_walk(walk) {
                            Some(walk) if walk.follows_a_run && !begins => {
                                let script = walk.script.display();
                                self.fail(format!(
                                    "ended the walk after {script} and no run began"
                                ));
                            }
                            Some(_) => {}
                            None => self
                                .fail(format!("recalled {walk:?}, which the player does not walk")),
                        }
                    }
                    Effect::Launch(launch) => {
                        let given = self.started_job().and_then(|id| self.inputs.get(&id));
                        if given != Some(&launch.inputs) {
                            let (script, inputs) = (launch.entry.display(), &launch.inputs);
                            let fault = format!(
                                "{script} launched with {inputs:?}, and it was given {given:?}"
                            );
                            self.fail(fault);
                        }
                        self.launch(launch.entry);
                    }
                    Effect::Ended {
                        id,
                        script,
                        outcome,
                    } => {
                        let expected = self.ending.take().unwrap_or(Outcome::Stopped);
                        if outcome != expected {
                            let script = script.display();
                            self.fail(format!(
                                "{script} ended {outcome:?} on an event that ends it {expected:?}"
                            ));
                        }
                        self.accepted.insert(id);
                        *self.ended.entry(id).or_default() += 1;
                        let last = LastRun {
                            outcome: expected,
                            at: self.tab.now,
                            inputs: self.inputs.get(&id).cloned(),
                        };
                        self.showed = Some((script, Some(last)));
                        if let Some((by, start)) = self.replacing.take() {
                            self.open(by, start);
                        }
                    }
                    Effect::Stop | Effect::Refuse if self.live.is_empty() => {
                        self.fail("asked a run to stop when none is live");
                    }
                    Effect::Unask => {
                        self.reach("question closed by the tab");
                        if self.asked.take().is_none() {
                            self.fail("closed an inputs question that was not open");
                        }
                    }
                    Effect::Relog => self.relogging = true,
                    Effect::Return { account, asked } => {
                        self.reach("scripts left with their account");
                        for job in asked.waiting {
                            if self.asked_for.get(&job.id) != Some(&Some(account.clone())) {
                                let script = job.script.display();
                                self.fail(format!(
                                    "{script} left with {account:?}, which it was not asked for"
                                ));
                            }
                            self.removed.insert(job.id);
                        }
                    }
                    Effect::Stop | Effect::Refuse => {}
                    Effect::Log(..) => {}
                }
            }
        }

        fn open(&mut self, script: PathBuf, start: bool) {
            let shows = matches!(&self.showed, Some((shown, _)) if *shown == script);
            if !start || !shows {
                self.showed = Some((script, None));
            }
        }

        fn take_walk(&mut self, walk: RetreatId) -> Option<Walk> {
            let at = self.walks.iter().position(|sent| sent.id == walk)?;
            Some(self.walks.remove(at))
        }

        fn values(&mut self) -> Values {
            self.supplied += 1;
            let mut values = Values::new();
            values.insert("supplied".into(), self.supplied.into());
            values
        }

        fn started(&mut self, what: &str) {
            if self.halted {
                self.fail(format!("{what} after the person stopped"));
            }
        }

        fn launch(&mut self, script: PathBuf) {
            self.started("a launch");
            if !self.live.is_empty() {
                self.fail("launched a run while another is live");
            }
            if !self.walks.is_empty() {
                self.fail("launched a run while the player still walks somewhere safe");
            }
            let Some(Current::Starting { job, .. }) = &self.jobs.current else {
                return self.fail("launched without a job that is starting");
            };
            let id = job.id;
            if let (Some(who), Some(first)) = (self.who(), self.bound.get(&id))
                && first != who
            {
                let fault = format!("a job first run as {first:?} launched as {who:?}");
                self.fail(fault);
            }
            if let (Some(who), Some(Some(account))) = (self.who(), self.asked_for.get(&id))
                && account != who
            {
                let fault = format!("a script asked for {account:?} launched as {who:?}");
                self.fail(fault);
            }
            self.began.insert(id);
            if !self.launched.insert(id) {
                self.reach("restarted");
            }
            if self.dice.chance(if self.ran.is_some() { 4 } else { 1 }, 12) {
                self.unlaunched = true;
                let (message, stack) = ("no thread".to_owned(), None);
                let failed = Event::Launched(Err(message.clone()));
                return self.end_with(Outcome::Failed { message, stack }, failed);
            }
            self.runs += 1;
            self.live.push(script);
            self.send(Event::Launched(Ok(self.runs)));
        }

        fn started_job(&self) -> Option<EntryId> {
            match &self.jobs.current {
                Some(
                    Current::Starting { job, .. }
                    | Current::Running { job, .. }
                    | Current::Stopping { job, .. },
                ) => Some(job.id),
                _ => None,
            }
        }

        fn know(&mut self, character: &AccountId) {
            if let Some(id) = self.started_job() {
                self.bound.entry(id).or_insert_with(|| character.clone());
            }
        }

        fn go(&mut self, started: bool, event: Event<u32>) {
            if started {
                self.halted = false;
            }
            self.send(event);
        }

        fn own(&mut self, account: AccountId) -> Option<AccountId> {
            if self.expected.is_none() {
                for asked_for in self.asked_for.values_mut() {
                    asked_for.get_or_insert_with(|| account.clone());
                }
            }
            self.expected.replace(account)
        }

        fn identify(&mut self, character: AccountId) {
            let known = self.own(character.clone());
            if known.is_some_and(|known| known != character) {
                if self.jobs.queue.playing && !self.jobs.queue.waiting.is_empty() {
                    self.reach("list paused for another character");
                }
                self.list_halted = Some("another character was identified");
            }
            self.know(&character);
            self.send(Event::Identified(character));
        }

        fn come_online(&mut self) {
            let character = match &self.expected {
                Some(last) if self.dice.chance(2, 3) => last.clone(),
                _ => self.dice.character(),
            };
            self.identify(character);
            self.tab.online = true;
            self.send(Event::Online);
        }

        fn sign_in(&mut self) {
            let account = self.dice.character();
            self.tab.online = false;
            self.own(account.clone());
            self.send(Event::SigningIn(account));
            if self.dice.chance(1, 2) {
                self.take();
            }
        }

        fn listed(&self, script: &Path, values: Option<&Values>) -> Vec<EntryId> {
            let waiting = self.jobs.queue.waiting.iter();
            let listed = waiting.filter(|job| job.script == script && job.values() == values);
            listed.map(|job| job.id).collect()
        }

        fn request(&mut self, replace: bool) -> Asked {
            let script = self.dice.script();
            let values = if self.dice.chance(1, 2) {
                self.jobs
                    .queue
                    .waiting
                    .iter()
                    .find(|job| job.script == script)
                    .and_then(Job::values)
                    .cloned()
            } else {
                None
            };
            Asked {
                claim: None,
                script,
                values: values.unwrap_or_else(|| self.values()),
                replace,
            }
        }

        fn ask(&mut self) {
            let replace = self.dice.chance(1, 2);
            let asked = self.request(replace);
            let (script, values, replace) =
                (asked.script.clone(), asked.values.clone(), asked.replace);
            let before = self.listed(&script, Some(&values));
            if !before.is_empty() {
                self.reach(if replace {
                    "asked to replace a script that waits"
                } else {
                    "asked again for a script that waits"
                });
            }
            let mut after = Vec::new();
            self.played();
            let effects = self.edited(if replace { "ask to replace" } else { "ask" }, |queue| {
                queue.ask(asked);
                let listed = queue
                    .waiting
                    .iter()
                    .filter(|job| job.script == script && job.values() == Some(&values));
                after = listed.map(|job| job.id).collect();
            });
            let expected = if replace { 1 } else { before.len().max(1) };
            if after.len() != expected {
                let (script, listed) = (script.display(), after.len());
                self.fail(format!(
                    "{script} was asked for and waits {listed} times, expected {expected}"
                ));
            }
            for id in after.iter().filter(|id| !before.contains(id)) {
                self.accepted.insert(*id);
                self.inputs.insert(*id, Supplied::Values(values.clone()));
                self.asked_for.insert(*id, self.expected.clone());
            }
            if let Some(claimed) = before.first().filter(|_| !replace) {
                self.asked_for.insert(*claimed, self.expected.clone());
            }
            let replaced = before.iter().filter(|id| !after.contains(id));
            self.removed.extend(replaced);
            self.carry_out(effects, false);
        }

        fn take(&mut self) {
            let mut carried = Queue::default();
            for _ in 0..=self.dice.roll(2) {
                let replace = self.dice.chance(1, 3);
                carried.ask(self.request(replace));
            }
            let arriving = carried.waiting.clone();
            let before: Vec<Vec<EntryId>> = arriving
                .iter()
                .map(|job| self.listed(&job.script, job.values()))
                .collect();
            let mut after = Vec::new();
            self.played();
            let effects = self.edited("take a launch's list", |queue| {
                queue.take(carried);
                after.clone_from(&queue.waiting);
            });
            for (job, before) in arriving.into_iter().zip(before) {
                if !before.is_empty() {
                    self.reach("a launch carried a script that waits");
                }
                let listed = after.iter().filter(|listed| {
                    listed.script == job.script && listed.values() == job.values()
                });
                let expected = if job.ahead { 1 } else { before.len().max(1) };
                let listed = listed.count();
                if listed != expected {
                    let script = job.script.display();
                    self.fail(format!(
                        "{script} arrived with a launch and waits {listed} times, expected \
                         {expected}"
                    ));
                }
                if after.iter().any(|listed| listed.id == job.id) {
                    self.accepted.insert(job.id);
                    self.inputs
                        .extend(job.supplied().map(|inputs| (job.id, inputs)));
                    self.asked_for.insert(job.id, self.expected.clone());
                } else if let Some(claimed) = before.first() {
                    self.asked_for.insert(*claimed, self.expected.clone());
                }
                let replaced = |id: &EntryId| !after.iter().any(|listed| listed.id == *id);
                self.removed.extend(before.into_iter().filter(replaced));
            }
            self.carry_out(effects, false);
        }

        fn follow(&mut self) -> bool {
            let online = self.tab.online;
            match &self.jobs.current {
                Some(Current::Starting {
                    job,
                    step: Step::Checking { .. },
                    ..
                }) => self.answer_check(job.id),
                Some(Current::Starting {
                    step: Step::Retreating { walk, .. },
                    ..
                }) => self.arrive(*walk),
                Some(Current::Stopping { .. }) => self.end_run(),
                Some(Current::Held {
                    until: Until::Online,
                    ..
                }) if !online => self.come_online(),
                Some(Current::Held {
                    until: Until::Dropped,
                    ..
                }) if online => self.go_offline(),
                _ => return false,
            }
            true
        }

        fn go_offline(&mut self) {
            let was = std::mem::take(&mut self.tab.online);
            let lost = self.dice.chance(if was { 2 } else { 1 }, 3);
            self.relogging = false;
            self.send(Event::Offline { lost });
        }

        fn played(&mut self) {
            (self.halted, self.list_halted) = (false, None);
        }

        fn answer_check(&mut self, id: EntryId) {
            let inputs = self
                .dice
                .chance(2, 3)
                .then(|| Supplied::Values(self.values()));
            self.offered = inputs.clone();
            self.send(Event::Checked { id, inputs });
            if self.jobs.asking(id) {
                self.asked = self.jobs.script().cloned();
            }
        }

        fn arrive(&mut self, walk: RetreatId) {
            let failed = self.dice.chance(1, 6).then(|| "blocked".to_owned());
            let arrived = Event::Retreated {
                walk,
                failed: failed.clone(),
            };
            let Some(walked) = self.take_walk(walk) else {
                self.reach("an earlier retreat answered");
                let (before, did) = (self.jobs.clone(), self.did);
                self.send(arrived);
                if self.jobs != before || self.did != did {
                    self.fail(format!(
                        "an answer to {walk:?}, which nothing waits for, changed the tab"
                    ));
                }
                return;
            };
            self.send(arrived);
            if failed.is_some() {
                self.reach(if walked.follows_a_run {
                    "walk after the run failed"
                } else {
                    "walk before the run failed"
                });
            }
            let expected: Vec<_> = failed
                .map(|error| (walked.script, error))
                .into_iter()
                .collect();
            let logged = std::mem::take(&mut self.blocked);
            if logged != expected {
                self.fail(format!(
                    "a walk logged the failures {logged:?}, not {expected:?}"
                ));
            }
        }

        fn step(&mut self) {
            self.tab.now += Duration::from_secs(1);
            (self.ran, self.unlaunched, self.offered) = (None, false, None);
            self.steps += 1;
            if self.steps.is_multiple_of(5) {
                self.jobs.ask(!self.jobs.asked);
                self.published();
            }
            if self.dice.chance(1, 3) && self.follow() {
                return;
            }
            match self.dice.roll(45) {
                0..=1 => {
                    let start = self.dice.chance(1, 2);
                    self.halted = !start;
                    let script = self.dice.script();
                    let load = Event::Load {
                        script: script.clone(),
                        start,
                    };
                    if self.live.is_empty() {
                        self.send(load);
                        self.open(script, start);
                    } else {
                        self.send(load);
                    }
                }
                2..=3 => {
                    let again = self.dice.chance(1, 2);
                    if again && let Some((_, Some(last))) = &self.showed {
                        self.offered = last.inputs.clone();
                    }
                    self.go(!self.jobs.busy(), Event::Start { again });
                }
                4..=5 => {
                    let launch = Launch {
                        entry: self.dice.script(),
                        inputs: Supplied::Values(self.values()),
                    };
                    self.asked.take_if(|asked| *asked == launch.entry);
                    self.offered = Some(launch.inputs.clone());
                    self.go(!self.jobs.busy(), Event::Run(launch));
                }
                6..=9 => {
                    if let Some(id) = self.dice.recent(&self.checks) {
                        self.answer_check(id);
                    }
                }
                10 => {
                    let asked = self.jobs.script().cloned();
                    let script = asked
                        .filter(|_| self.dice.chance(1, 2))
                        .unwrap_or_else(|| self.dice.script());
                    self.asked.take_if(|asked| *asked == script);
                    self.send(Event::Unasked(script));
                }
                11..=14 => {
                    if let Some(walk) = self.dice.recent(&self.retreats) {
                        self.arrive(walk);
                    }
                }
                15..=19 => self.end_run(),
                20..=21 => {
                    self.halted = true;
                    self.send(Event::Stop);
                }
                22 => self.send(Event::Skip),
                23..=25 => {
                    let run = match &self.jobs.current {
                        Some(Current::Running { since, .. }) if self.dice.chance(3, 4) => *since,
                        _ => self.tab.now,
                    };
                    let action = if self.dice.chance(1, 2) {
                        Action::Restart
                    } else {
                        Action::Relogin
                    };
                    let fired = Fired {
                        run,
                        trigger: Trigger::Stalled,
                        action,
                        minutes: 15,
                    };
                    self.send(Event::Watchdog { fired, action });
                }
                26 => {
                    let character = self.dice.character();
                    self.identify(character);
                }
                27..=29 => self.go_offline(),
                30..=33 => self.come_online(),
                34..=36 => {
                    let (script, play) = (self.dice.script(), self.dice.chance(1, 2));
                    if play {
                        self.played();
                    }
                    self.add("add to the list", |queue, values| {
                        let added = queue.add(script, values);
                        if play {
                            queue.play();
                        }
                        added
                    });
                }
                37 => {
                    if !self.jobs.queue.waiting.is_empty() {
                        self.played();
                    }
                    self.edit("play the list", Queue::play);
                }
                38..=39 => self.sign_in(),
                40..=42 => self.ask(),
                _ => self.tidy(),
            }
        }

        fn end_run(&mut self) {
            let Some(script) = self.live.pop() else {
                return;
            };
            let (job, why) = match self.jobs.current.clone() {
                Some(Current::Stopping { job, why, .. }) => (job, Some(why)),
                Some(Current::Running { job, .. }) => (job, None),
                current => return self.fail(format!("a run is live under {current:?}")),
            };
            let outcome = self.dice.outcome(why.is_some());
            let left =
                matches!(outcome, Outcome::Exited { logout, close_tab } if logout || close_tab);
            if left {
                if self.jobs.queue.playing && !self.jobs.queue.waiting.is_empty() {
                    self.reach("list halted by a script that left");
                }
                self.list_halted = Some("a script logged out or closed its tab");
            }
            if let Some(Why::Replaced { by, start }) = &why {
                self.replacing = Some((by.clone(), *start));
            }
            self.ran = (!left).then_some(script);
            self.end_with(outcome.clone(), Event::RunEnded(outcome.clone()));
            let rests = self.jobs.status.can_run && self.tab.safe && self.tab.online;
            let walks = self.walks.iter().any(|walk| walk.follows_a_run);
            let expected = rests && !left;
            if expected && self.unlaunched {
                self.reach("walk after a run whose next entry never launched");
            }
            if walks != expected {
                self.fail(format!(
                    "after a run ended {outcome:?} the player walks somewhere safe: {walks}, \
                     expected {expected}"
                ));
            }
            let after = &self.jobs.current;
            let fault = match &why {
                Some(Why::Replaced { by, start: true }) => !matches!(
                    after,
                    Some(Current::Starting { job, step: Step::Checking { .. }, .. })
                        if job.script == *by && !job.listed()
                ),
                Some(Why::Replaced { by, start: false }) => match after {
                    Some(Current::Loaded { script }) => script != by,
                    Some(current) => !current
                        .job()
                        .is_some_and(|next| next.listed() && next.id != job.id),
                    None => true,
                },
                Some(Why::Watchdog(_) | Why::ConnectionLost) if outcome == Outcome::Stopped => {
                    false
                }
                _ => self.unended().contains(&job.id),
            };
            if fault {
                let after = format!("{after:?}");
                self.fail(format!(
                    "a run stopped for {why:?} ended {outcome:?} into {after}"
                ));
            }
        }

        fn tidy(&mut self) {
            let waiting: Vec<EntryId> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
            match (self.dice.roll(6), self.dice.pick(&waiting)) {
                (0, Some(id)) => {
                    self.removed.insert(id);
                    self.edit("remove from the list", |queue| queue.remove(id));
                }
                (1, Some(id)) => {
                    self.inputs.remove(&id);
                    self.edit("unset inputs", |queue| queue.set_values(id, None));
                }
                (2, Some(id)) => {
                    let values = self.values();
                    self.inputs.insert(id, Supplied::Values(values.clone()));
                    self.edit("set inputs", |queue| queue.set_values(id, Some(values)));
                }
                (3, Some(id)) => {
                    self.edit("move in the list", |queue| queue.move_entry(id, waiting[0]));
                }
                (4, _) => {
                    self.removed.extend(&waiting);
                    self.edit("clear the list", Queue::clear);
                }
                _ => self.edit("clear what ended", Queue::clear_finished),
            }
        }

        fn unended(&self) -> Vec<EntryId> {
            let current = match &self.jobs.current {
                Some(Current::Held { job, .. }) => Some(job.id),
                _ => self.started_job(),
            };
            let waiting = self.jobs.queue.waiting.iter().map(|job| job.id);
            waiting.chain(current).collect()
        }

        fn stage(&self) -> &'static str {
            match &self.jobs.current {
                None => "nothing loaded",
                Some(Current::Disabled { .. }) => "disabled",
                Some(Current::Loaded { .. }) => "loaded",
                Some(Current::Starting { step, .. }) => match step {
                    Step::Checking { .. } => "checking inputs",
                    Step::Asking { .. } => "asking for inputs",
                    Step::Retreating { .. } => "retreating before the run",
                    Step::Launching { .. } => "launching",
                },
                Some(Current::Running { .. }) => "running",
                Some(Current::Stopping { why, .. }) => match why {
                    Why::User => "stopping for the person",
                    Why::Skipped => "stopping to skip",
                    Why::Replaced { .. } => "stopping for another file",
                    Why::Watchdog(_) => "stopping for the watchdog",
                    Why::ConnectionLost => "stopping for a lost connection",
                    Why::CharacterChanged => "stopping for another character",
                },
                Some(Current::Held { until, .. }) => match until {
                    Until::Online => "held until online",
                    Until::Dropped => "held until the relog drops",
                },
                Some(Current::Ended(_)) if self.jobs.leaving.is_some() => {
                    "retreating after the run"
                }
                Some(Current::Ended(_)) => "ended",
            }
        }

        fn check(&mut self) {
            self.reach(self.stage());
            let holds = self.jobs.run().is_some();
            if self.live.len() > 1 || holds == self.live.is_empty() {
                let live = self.live.len();
                self.fail(format!(
                    "{live} runs are live and the tab holds one: {holds}"
                ));
            }

            let unended = self.unended();
            self.accepted.extend(&unended);
            for id in &self.accepted {
                let ended = self.ended.get(id).copied().unwrap_or(0);
                let gone = !unended.contains(id) && !self.removed.contains(id);
                let expected = u32::from(gone && self.began.contains(id));
                if ended != expected {
                    self.fault
                        .get_or_insert(format!("{id:?} ended {ended} times, expected {expected}"));
                }
            }

            let asking = match &self.jobs.current {
                Some(Current::Starting {
                    job,
                    step: Step::Asking { .. },
                    ..
                }) => Some(&job.script),
                _ => None,
            };
            if asking != self.asked.as_ref() {
                let open = format!("{:?}", self.asked);
                self.fail(format!(
                    "the tab asks for the inputs of {asking:?} and the question open is for {open}"
                ));
            }

            let pending = self.jobs.retreat();
            let walks: Vec<RetreatId> = self.walks.iter().map(|walk| walk.id).collect();
            if walks != pending.as_slice() {
                self.fail(format!(
                    "the player walks {walks:?} and the tab waits for {pending:?}"
                ));
            }

            let held = matches!(self.jobs.current, Some(Current::Held { .. }));
            if held && self.tab.online && !self.relogging {
                self.fail("a script waits to restart on an online tab that was not asked to relog");
            }

            let status = self.jobs.status.clone();
            let begun = |id| self.began.contains(&id);
            let stopped = |since| {
                self.jobs.script().cloned().map(|entry| Shown {
                    entry,
                    phase: ScriptPhase::Stopped,
                    since,
                })
            };
            let showed = self.showed.as_ref().and_then(|(script, last)| {
                let last = last.as_ref()?;
                Some(Shown {
                    entry: script.clone(),
                    phase: ScriptPhase::ended(&last.outcome),
                    since: Some(last.at),
                })
            });
            let expected = match &self.jobs.current {
                _ if self.started_job().is_some_and(begun) => stopped(None),
                Some(Current::Held { since, .. }) => stopped(Some(*since)),
                _ => showed,
            };
            let leaves = status.left.clone();
            if leaves != expected {
                let fault = format!("a tab closed now would leave {leaves:?}, not {expected:?}");
                self.fail(fault);
            }

            if let (Some(Current::Ended(_)), Some((script, Some(last)))) =
                (&self.jobs.current, &self.showed)
            {
                let tab = Tab {
                    safe: false,
                    ..self.tab
                };
                let effects = self.jobs.clone().handle(Event::Start { again: true }, &tab);
                let reruns = effects.iter().find_map(|effect| match effect {
                    Effect::Launch(launch) => Some(&launch.inputs),
                    _ => None,
                });
                if reruns != last.inputs.as_ref() {
                    let (script, ran) = (script.display(), &last.inputs);
                    let fault = format!(
                        "starting {script} again would run it with {reruns:?}, and it ran with \
                         {ran:?}"
                    );
                    self.fail(fault);
                }
            }

            let waiting: Vec<EntryId> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
            let before = std::mem::replace(&mut self.waiting, waiting);
            let taken = |id: &EntryId| !self.waiting.contains(id) && !self.removed.contains(id);
            if let Some(why) = self.list_halted
                && before.iter().any(taken)
            {
                self.fail(format!("a list entry started after {why}"));
            }

            let queued = matches!(&status.shown, Some(shown) if shown.phase == ScriptPhase::Queued);
            let (can_stop, next) = (status.can_stop, queued);
            let mut stopped = self.jobs.clone();
            let effects = stopped.handle(Event::Stop, &self.tab);
            let waits = |jobs: &Jobs<u32>| jobs.queue.playing && !jobs.queue.waiting.is_empty();
            let changes = !effects.is_empty()
                || stopped.current != self.jobs.current
                || stopped.queue.waiting != self.jobs.queue.waiting
                || stopped.queue.ended != self.jobs.queue.ended
                || waits(&stopped) != waits(&self.jobs);
            if can_stop != changes {
                self.fail(format!(
                    "can stop is {can_stop} and stopping changes something: {changes}"
                ));
            }
            if can_stop && unended.is_empty() {
                self.fail("can stop with no job left to stop");
            }
            let going = matches!(
                self.jobs.current,
                Some(Current::Starting { .. } | Current::Running { .. } | Current::Held { .. })
            );
            if going && !can_stop {
                self.fail("a job is going and cannot be stopped");
            }
            let other = Launch {
                entry: "other.ts".into(),
                inputs: Supplied::Values(Values::new()),
            };
            let mut run = self.jobs.clone();
            run.handle(Event::Run(other), &self.tab);
            let starts = matches!(
                &run.current,
                Some(Current::Starting { job, .. }) if job.script == Path::new("other.ts")
            );
            if status.can_run != starts {
                let can_run = status.can_run;
                self.fail(format!(
                    "can run is {can_run} and running another script starts it: {starts}"
                ));
            }
            let mut replaced = self.jobs.clone();
            replaced.handle(load("other.ts", true), &self.tab);
            if replaced.run().is_some() {
                replaced.handle(Event::RunEnded(Outcome::Stopped), &self.tab);
            }
            let replaces = matches!(
                &replaced.current,
                Some(Current::Starting { job, .. }) if job.script == Path::new("other.ts")
            );
            if !replaces || replaced.queue.playing {
                let playing = replaced.queue.playing;
                self.fail(format!(
                    "loading another script to start starts it: {replaces}, and leaves the list \
                     playing: {playing}"
                ));
            }
            let mut settled = self.jobs.clone();
            if matches!(settled.current, Some(Current::Stopping { .. })) {
                settled.handle(Event::RunEnded(Outcome::Stopped), &self.tab);
            }
            let busy_with = |jobs: &Jobs<u32>| {
                let job = jobs.current.as_ref().and_then(Current::job);
                job.filter(|_| jobs.busy()).map(|job| job.id)
            };
            let job = busy_with(&self.jobs);
            let kept = job.is_some() && busy_with(&settled) == job;
            if status.keeps != kept {
                let keeps = status.keeps;
                self.fail(format!(
                    "keeps is {keeps} and the tab still holds its job once any stop ends: {kept}"
                ));
            }
            let mut again = self.jobs.clone();
            again.handle(Event::Start { again: true }, &self.tab);
            let restarts = again.current != self.jobs.current
                && matches!(
                    (&again.current, &status.shown),
                    (Some(Current::Starting { job, .. }), Some(shown)) if job.script == shown.entry
                );
            let failed = matches!(
                (&self.jobs.current, &self.showed),
                (Some(Current::Ended(_)), Some((_, Some(last))))
                    if matches!(last.outcome, Outcome::Failed { .. } | Outcome::Killed(_))
            );
            let retries = restarts && failed && !queued;
            if status.can_retry != retries {
                let can_retry = status.can_retry;
                self.fail(format!(
                    "can retry is {can_retry}, the shown script failed: {}, and starting it \
                     again starts it: {restarts}",
                    failed && !queued
                ));
            }
            let waits = matches!(
                status.shown.as_ref().map(|shown| &shown.phase),
                Some(ScriptPhase::Asking | ScriptPhase::NeedsInput)
            );
            if status.asks != waits {
                self.fail("the status and the phase differ on whether the script asks");
            }
            if next && self.jobs.busy() {
                self.fail("the tab shows the next in its list over the job it holds");
            }

            if let (Some(who), Some(id)) = (self.who().cloned(), self.started_job()) {
                let first = self.bound.entry(id).or_insert_with(|| who.clone());
                if *first != who && matches!(self.jobs.current, Some(Current::Running { .. })) {
                    self.fail(format!("a run keeps going after {who:?} signed in"));
                }
            }
        }
    }

    fn play(seed: u64, trace: bool) -> (World, Option<String>) {
        let mut world = World::new(seed, trace);
        for _ in 0..HAPPENINGS {
            world.step();
            world.check();
            if let Some(fault) = world.fault.take() {
                return (world, Some(fault));
            }
        }
        (world, None)
    }

    fn run_sequences(sequences: u64) {
        let mut reached = BTreeMap::new();
        let (mut runs, mut jobs) = (0, 0);
        for seed in 0..sequences {
            let (world, fault) = play(seed, false);
            if let Some(fault) = fault {
                let trail = play(seed, true).0.trail.unwrap_or_default().join("\n");
                panic!("seed {seed}: {fault}\n{trail}");
            }
            runs += u64::from(world.runs);
            jobs += world.accepted.len();
            for (stage, times) in world.reached {
                *reached.entry(stage).or_insert(0) += times;
            }
        }
        println!(
            "{sequences} sequences of {HAPPENINGS} happenings, checked after each: \
             {jobs} jobs accepted, {runs} runs launched"
        );
        for (stage, times) in &reached {
            println!("{times:>9}  {stage}");
        }
        assert_eq!(reached.get("launching"), None);
        for stage in [
            "nothing loaded",
            "loaded",
            "checking inputs",
            "asking for inputs",
            "retreating before the run",
            "running",
            "stopping for the person",
            "stopping to skip",
            "stopping for another file",
            "stopping for the watchdog",
            "stopping for a lost connection",
            "stopping for another character",
            "held until online",
            "held until the relog drops",
            "retreating after the run",
            "ended",
            "restarted",
            "restart refused",
            "list paused for another character",
            "list halted by a script that left",
            "walk recalled",
            "walk before the run failed",
            "walk after the run failed",
            "walk after a run whose next entry never launched",
            "an earlier retreat answered",
            "question closed by the tab",
            "asked again for a script that waits",
            "asked to replace a script that waits",
            "a launch carried a script that waits",
            "scripts left with their account",
        ] {
            let times = reached.get(stage).copied().unwrap_or(0);
            assert!(
                times >= sequences / 100,
                "{stage} was reached {times} times"
            );
        }
    }

    #[test]
    fn random_events_never_leave_a_tab_in_a_state_it_cannot_explain() {
        run_sequences(10_000);
    }

    #[test]
    #[ignore = "ten times the default run"]
    fn ten_times_as_many_random_events_never_leave_a_tab_in_a_state_it_cannot_explain() {
        run_sequences(100_000);
    }
}
