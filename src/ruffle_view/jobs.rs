#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::{
    queue::{Entry, EntryId, State},
    script_log::Event as Logged,
};
use crate::{
    accounts::AccountId,
    automation::watchdog::{Action, Fired},
    scripting::{Launch, Outcome, Supplied, Values},
};

#[derive(Debug, Clone, PartialEq)]
struct Job {
    id: EntryId,
    script: PathBuf,
    inputs: Inputs,
    listed: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Inputs {
    Saved,
    Missing,
    Given(Supplied),
}

impl Job {
    fn new(script: PathBuf, inputs: Inputs, listed: bool) -> Self {
        Self {
            id: EntryId::next(),
            script,
            inputs,
            listed,
        }
    }

    fn row(&self, state: State) -> Entry {
        let values = match &self.inputs {
            Inputs::Given(Supplied::Values(values)) => Some(values.clone()),
            Inputs::Saved | Inputs::Missing | Inputs::Given(Supplied::StoreUnreadable) => None,
        };
        Entry {
            id: self.id,
            script: self.script.clone(),
            values,
            state,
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
    pub(super) fn playing(&self) -> bool {
        self.playing
    }

    pub(super) fn ahead(&self) -> usize {
        self.waiting.len()
    }

    pub(super) fn waits_for(&self, script: &Path) -> bool {
        self.waiting.iter().any(|job| job.script == script)
    }

    pub(super) fn add(&mut self, script: PathBuf, values: Values) -> EntryId {
        self.insert(self.waiting.len(), script, values)
    }

    pub(super) fn add_next(&mut self, script: PathBuf, values: Values) -> EntryId {
        self.insert(0, script, values)
    }

    fn insert(&mut self, at: usize, script: PathBuf, values: Values) -> EntryId {
        let job = Job::new(script, Inputs::Given(Supplied::Values(values)), true);
        let id = job.id;
        self.waiting.insert(at, job);
        id
    }

    pub(super) fn play(&mut self) {
        self.playing = !self.waiting.is_empty();
    }

    pub(super) fn pause(&mut self) {
        self.playing = false;
    }

    pub(super) fn set_values(&mut self, id: EntryId, values: Option<Values>) {
        if let Some(job) = self.waiting.iter_mut().find(|job| job.id == id) {
            job.inputs = values.map_or(Inputs::Missing, |values| {
                Inputs::Given(Supplied::Values(values))
            });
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

    fn take_next(&mut self) -> Option<Job> {
        match self.waiting.first() {
            None => {
                self.playing = false;
                None
            }
            Some(job) if job.inputs == Inputs::Missing => None,
            Some(_) => Some(self.waiting.remove(0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Current<R> {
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
    Ended {
        job: Job,
        outcome: Outcome,
        at: Instant,
        leaving: bool,
    },
}

impl<R> Current<R> {
    fn job(&self) -> Option<&Job> {
        match self {
            Current::Loaded { .. } => None,
            Current::Starting { job, .. }
            | Current::Running { job, .. }
            | Current::Stopping { job, .. }
            | Current::Held { job, .. }
            | Current::Ended { job, .. } => Some(job),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Checking,
    Asking,
    Retreating(Launch),
    Launching,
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
    Retreated(EntryId),
    Launched(Result<R, String>),
    RunEnded(Outcome),
    Stop,
    Skip,
    Watchdog {
        fired: Fired,
        action: Action,
    },
    Identified(AccountId),
    Offline {
        lost: Option<AccountId>,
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
    Retreat(EntryId),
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
}

pub(super) struct Tab {
    pub(super) now: Instant,
    pub(super) who: Option<AccountId>,
    pub(super) safe: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Stage<'a> {
    Loaded,
    Starting,
    Running,
    NeedsYou,
    Stopping,
    Held,
    Ended(&'a Outcome),
}

pub(super) struct Seen<'a> {
    pub(super) stage: Option<Stage<'a>>,
    pub(super) since: Option<Instant>,
    pub(super) next: Option<&'a Path>,
    pub(super) watched: Option<Instant>,
    pub(super) busy: bool,
    pub(super) running: bool,
    pub(super) free: bool,
    pub(super) can_stop: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Jobs<R> {
    current: Option<Current<R>>,
    queue: Queue,
}

impl<R> Default for Jobs<R> {
    fn default() -> Self {
        Self {
            current: None,
            queue: Queue::default(),
        }
    }
}

impl<R> Jobs<R> {
    pub(super) fn handle(&mut self, event: Event<R>, tab: &Tab) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut ended = None;
        match event {
            Event::Load { script, start } => self.load(script, start, tab, &mut effects),
            Event::Start { again } => self.start_loaded(again, tab, &mut effects),
            Event::Run(launch) => self.run_with(launch, tab, &mut effects),
            Event::Checked { id, inputs } => self.checked(id, inputs, tab, &mut effects),
            Event::Unasked(script) => self.unasked(&script, tab, &mut effects),
            Event::Retreated(id) => self.retreated(id, &mut effects),
            Event::Launched(run) => self.launched(run, tab, &mut effects),
            Event::RunEnded(outcome) => ended = self.run_ended(outcome, tab, &mut effects),
            Event::Stop => {
                self.queue.pause();
                self.stop(Why::User, tab, &mut effects);
            }
            Event::Skip => self.stop(Why::Skipped, tab, &mut effects),
            Event::Watchdog { fired, action } => self.watchdog(fired, action, tab, &mut effects),
            Event::Identified(character) => self.identified(character, tab, &mut effects),
            Event::Offline { lost } => self.offline(lost, tab, &mut effects),
            Event::Online => {}
        }
        self.advance(ended.is_some(), tab, &mut effects);
        if let Some((id, true)) = ended
            && tab.safe
            && tab.who.is_some()
            && !self.busy()
        {
            if let Some(Current::Ended { job, leaving, .. }) = &mut self.current
                && job.id == id
            {
                *leaving = true;
            }
            effects.push(Effect::Retreat(id));
        }
        effects
    }

    pub(super) fn edit(&mut self, edit: impl FnOnce(&mut Queue), tab: &Tab) -> Vec<Effect> {
        let mut effects = Vec::new();
        edit(&mut self.queue);
        self.advance(false, tab, &mut effects);
        effects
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
        if start {
            let job = Job::new(script, Inputs::Saved, false);
            self.start(job, tab.who.clone(), true, tab, effects);
        } else {
            self.current = Some(Current::Loaded { script });
        }
    }

    fn start_loaded(&mut self, again: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let (script, inputs) = match &self.current {
            Some(Current::Ended { job, .. }) if again => (job.script.clone(), job.inputs.clone()),
            Some(Current::Ended { job, .. }) => (job.script.clone(), Inputs::Saved),
            Some(Current::Loaded { script }) => (script.clone(), Inputs::Saved),
            _ => return,
        };
        let job = Job::new(script, inputs, false);
        self.start(job, tab.who.clone(), true, tab, effects);
    }

    fn run_with(&mut self, launch: Launch, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(Current::Starting {
                mut job,
                character,
                step: Step::Asking,
                ..
            }) if job.script == launch.entry => {
                job.inputs = Inputs::Given(launch.inputs);
                self.start(job, character, true, tab, effects);
            }
            None | Some(Current::Loaded { .. } | Current::Ended { .. }) => {
                let job = Job::new(launch.entry, Inputs::Given(launch.inputs), false);
                self.start(job, tab.who.clone(), true, tab, effects);
            }
            current => self.current = current,
        }
    }

    fn start(
        &mut self,
        job: Job,
        character: Option<AccountId>,
        retreat: bool,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
        let step = match &job.inputs {
            Inputs::Saved | Inputs::Missing => {
                effects.push(Effect::Check {
                    id: job.id,
                    script: job.script.clone(),
                });
                Step::Checking
            }
            Inputs::Given(inputs) => {
                let launch = Launch {
                    entry: job.script.clone(),
                    inputs: inputs.clone(),
                };
                let place = job.listed.then(|| {
                    let at = self.queue.ended.len() + 1;
                    (at, at + self.queue.waiting.len())
                });
                effects.push(Effect::Log(job.script.clone(), Logged::Started { place }));
                if retreat && tab.safe {
                    effects.push(Effect::Retreat(job.id));
                    Step::Retreating(launch)
                } else {
                    effects.push(Effect::Launch(launch));
                    Step::Launching
                }
            }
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
                mut job,
                character,
                step: Step::Checking,
                since,
            }) if job.id == id => match inputs {
                Some(inputs) => {
                    job.inputs = Inputs::Given(inputs);
                    self.start(job, character, true, tab, effects);
                }
                None => {
                    self.current = Some(Current::Starting {
                        job,
                        character,
                        step: Step::Asking,
                        since,
                    });
                }
            },
            current => self.current = current,
        }
    }

    fn unasked(&mut self, script: &Path, tab: &Tab, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(Current::Starting {
                job,
                step: Step::Asking,
                ..
            }) if job.script == script => self.end(job, Outcome::Stopped, None, tab, effects),
            current => self.current = current,
        }
    }

    fn retreated(&mut self, id: EntryId, effects: &mut Vec<Effect>) {
        match self.current.take() {
            Some(Current::Starting {
                job,
                character,
                step: Step::Retreating(launch),
                since,
            }) if job.id == id => {
                effects.push(Effect::Launch(launch));
                self.current = Some(Current::Starting {
                    job,
                    character,
                    step: Step::Launching,
                    since,
                });
            }
            Some(Current::Ended {
                job,
                outcome,
                at,
                leaving: true,
            }) if job.id == id => {
                self.current = Some(Current::Ended {
                    job,
                    outcome,
                    at,
                    leaving: false,
                });
            }
            current => self.current = current,
        }
    }

    fn launched(&mut self, run: Result<R, String>, tab: &Tab, effects: &mut Vec<Effect>) {
        match (self.current.take(), run) {
            (
                Some(Current::Starting {
                    job,
                    character,
                    step: Step::Launching,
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
            }
            (
                Some(Current::Starting {
                    job,
                    step: Step::Launching,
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
            }
            (current, _) => self.current = current,
        }
    }

    fn run_ended(
        &mut self,
        outcome: Outcome,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) -> Option<(EntryId, bool)> {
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
        let stays =
            !matches!(outcome, Outcome::Exited { logout, close_tab } if logout || close_tab);
        let ran = (job.id, stays);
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
        Some(ran)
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
            }) => {
                let took = match step {
                    Step::Checking => None,
                    Step::Asking => {
                        effects.push(Effect::Unask);
                        None
                    }
                    Step::Retreating(_) | Step::Launching => {
                        Some(tab.now.saturating_duration_since(since))
                    }
                };
                self.end(job, Outcome::Stopped, took, tab, effects);
            }
            Some(Current::Held { job, .. }) => {
                self.end(job, Outcome::Stopped, Some(Duration::ZERO), tab, effects);
            }
            current => self.current = current,
        }
    }

    fn end(
        &mut self,
        job: Job,
        outcome: Outcome,
        took: Option<Duration>,
        tab: &Tab,
        effects: &mut Vec<Effect>,
    ) {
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
        if job.listed {
            let state = State::Ended {
                outcome: outcome.clone(),
                took: took.unwrap_or_default(),
            };
            self.queue.ended.push(job.row(state));
        }
        if let Outcome::Exited { logout, close_tab } = outcome
            && (logout || close_tab)
        {
            self.queue.pause();
        }
        self.current = Some(Current::Ended {
            job,
            outcome,
            at: tab.now,
            leaving: false,
        });
    }

    fn watchdog(&mut self, fired: Fired, action: Action, tab: &Tab, effects: &mut Vec<Effect>) {
        let Some(who) = &tab.who else {
            return;
        };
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
                    character: Some(character.unwrap_or_else(|| who.clone())),
                    run,
                    since,
                    why: Why::Watchdog(action),
                });
            }
            current => self.current = current,
        }
    }

    fn identified(&mut self, who: AccountId, tab: &Tab, effects: &mut Vec<Effect>) {
        let Some(
            Current::Starting { job, character, .. }
            | Current::Running { job, character, .. }
            | Current::Stopping { job, character, .. },
        ) = &mut self.current
        else {
            return;
        };
        if *character.get_or_insert_with(|| who.clone()) == who {
            return;
        }
        effects.push(Effect::Log(job.script.clone(), Logged::CharacterChanged));
        if self.run().is_some() {
            effects.push(Effect::Refuse);
        }
        self.queue.pause();
        self.stop(Why::CharacterChanged, tab, effects);
    }

    fn offline(&mut self, lost: Option<AccountId>, tab: &Tab, effects: &mut Vec<Effect>) {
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
                Some(account),
            ) => {
                effects.push(Effect::Stop);
                self.current = Some(Current::Stopping {
                    job,
                    character: Some(character.unwrap_or(account)),
                    run,
                    since,
                    why: Why::ConnectionLost,
                });
            }
            (
                Some(Current::Starting {
                    job,
                    character,
                    step: Step::Retreating(_),
                    ..
                }),
                Some(account),
            ) => {
                effects.push(Effect::Log(job.script.clone(), Logged::Interrupted));
                self.current = Some(Current::Held {
                    job,
                    character: character.unwrap_or(account),
                    until: Until::Online,
                    since: tab.now,
                });
            }
            (current, _) => self.current = current,
        }
    }

    fn advance(&mut self, continuing: bool, tab: &Tab, effects: &mut Vec<Effect>) {
        let Some(who) = &tab.who else {
            return;
        };
        if let Some(Current::Held {
            until: Until::Online,
            ..
        }) = &self.current
            && let Some(Current::Held { job, character, .. }) = self.current.take()
        {
            if character == *who {
                self.start(job, Some(character), true, tab, effects);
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
            self.start(job, Some(who.clone()), !continuing, tab, effects);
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
            Some(Current::Starting { job, step: Step::Asking, .. }) if job.id == id
        )
    }

    pub(super) fn queue(&self) -> &Queue {
        &self.queue
    }

    pub(super) fn entries(&self) -> Vec<Entry> {
        let ended = self.queue.ended.iter().cloned();
        let running = self
            .listed()
            .map(|(job, started)| job.row(State::Running { started }));
        let waiting = self.queue.waiting.iter().map(|job| job.row(State::Waiting));
        ended.chain(running).chain(waiting).collect()
    }

    fn listed(&self) -> Option<(&Job, Instant)> {
        match &self.current {
            Some(
                Current::Starting { job, since, .. }
                | Current::Running { job, since, .. }
                | Current::Stopping { job, since, .. }
                | Current::Held { job, since, .. },
            ) if job.listed => Some((job, *since)),
            _ => None,
        }
    }

    pub(super) fn seen(&self, asked: bool) -> Seen<'_> {
        let (stage, since) = match &self.current {
            None => (None, None),
            Some(Current::Loaded { .. }) => (Some(Stage::Loaded), None),
            Some(Current::Starting {
                step: Step::Asking,
                since,
                ..
            }) => (Some(Stage::NeedsYou), Some(*since)),
            Some(Current::Starting { since, .. }) => (Some(Stage::Starting), Some(*since)),
            Some(Current::Running { since, .. }) if asked => (Some(Stage::NeedsYou), Some(*since)),
            Some(Current::Running { since, .. }) => (Some(Stage::Running), Some(*since)),
            Some(Current::Stopping { since, .. }) => (Some(Stage::Stopping), Some(*since)),
            Some(Current::Held { since, .. }) => (Some(Stage::Held), Some(*since)),
            Some(Current::Ended {
                at, leaving: true, ..
            }) => (Some(Stage::Stopping), Some(*at)),
            Some(Current::Ended { outcome, at, .. }) => (Some(Stage::Ended(outcome)), Some(*at)),
        };
        let busy = self.busy();
        let halted = matches!(&self.current, Some(Current::Stopping { why, .. }) if why.halts());
        let next = self.queue.waiting.first().filter(|_| self.queue.playing);
        Seen {
            stage,
            since,
            next: next.filter(|_| !busy).map(|job| job.script.as_path()),
            watched: since.filter(|_| stage == Some(Stage::Running)),
            busy,
            running: busy && stage != Some(Stage::Held),
            free: !busy && next.is_none(),
            can_stop: (busy && !halted) || next.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap, HashSet};

    use super::*;
    use crate::{automation::watchdog::Trigger, scripting::Limit};

    const SEQUENCES: u64 = 100_000;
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

    struct World {
        jobs: Jobs<u32>,
        tab: Tab,
        dice: Dice,
        last: Option<AccountId>,
        runs: u32,
        live: Vec<u32>,
        launched: HashSet<EntryId>,
        bound: HashMap<EntryId, AccountId>,
        checks: Vec<EntryId>,
        retreats: Vec<EntryId>,
        accepted: HashSet<EntryId>,
        ended: HashMap<EntryId, u32>,
        removed: HashSet<EntryId>,
        halted: bool,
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
                    who: None,
                    safe: seed.is_multiple_of(2),
                },
                dice: Dice(seed),
                last: None,
                runs: 0,
                live: Vec::new(),
                launched: HashSet::new(),
                bound: HashMap::new(),
                checks: Vec::new(),
                retreats: Vec::new(),
                accepted: HashSet::new(),
                ended: HashMap::new(),
                removed: HashSet::new(),
                halted: false,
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

        fn send(&mut self, event: Event<u32>) {
            if let Some(trail) = &mut self.trail {
                trail.push(format!("{event:?} as {:?}", self.tab.who));
            }
            let effects = self.jobs.handle(event, &self.tab);
            self.carry_out(effects);
        }

        fn edit(&mut self, what: &str, edit: impl FnOnce(&mut Queue)) {
            if let Some(trail) = &mut self.trail {
                trail.push(format!("{what} as {:?}", self.tab.who));
            }
            let effects = self.jobs.edit(edit, &self.tab);
            self.carry_out(effects);
        }

        fn carry_out(&mut self, effects: Vec<Effect>) {
            for effect in effects {
                if let Some(trail) = &mut self.trail {
                    trail.push(format!("    {effect:?}"));
                }
                match effect {
                    Effect::Check { id, .. } => {
                        self.started("a check");
                        self.accepted.insert(id);
                        self.checks.push(id);
                    }
                    Effect::Log(_, Logged::Started { .. }) => self.started("a start"),
                    Effect::Log(_, Logged::NotRestarted) => self.reach("restart refused"),
                    Effect::Retreat(id) => {
                        self.accepted.insert(id);
                        self.retreats.push(id);
                    }
                    Effect::Launch(_) => self.launch(),
                    Effect::Ended { id, .. } => {
                        self.accepted.insert(id);
                        *self.ended.entry(id).or_default() += 1;
                    }
                    Effect::Stop | Effect::Refuse if self.live.is_empty() => {
                        self.fail("asked a run to stop when none is live");
                    }
                    Effect::Stop | Effect::Refuse | Effect::Relog | Effect::Unask => {}
                    Effect::Log(..) => {}
                }
            }
        }

        fn started(&mut self, what: &str) {
            if self.halted {
                self.fail(format!("{what} after the person stopped"));
            }
        }

        fn launch(&mut self) {
            self.started("a launch");
            if !self.live.is_empty() {
                self.fail("launched a run while another is live");
            }
            let Some(Current::Starting { job, .. }) = &self.jobs.current else {
                return self.fail("launched without a job that is starting");
            };
            let id = job.id;
            if let (Some(who), Some(first)) = (&self.tab.who, self.bound.get(&id))
                && first != who
            {
                let fault = format!("a job first run as {first:?} launched as {who:?}");
                self.fail(fault);
            }
            if !self.launched.insert(id) {
                self.reach("restarted");
            }
            if self.dice.chance(1, 12) {
                return self.send(Event::Launched(Err("no thread".into())));
            }
            self.runs += 1;
            self.live.push(self.runs);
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

        fn come_online(&mut self) {
            let character = match &self.last {
                Some(last) if self.dice.chance(2, 3) => last.clone(),
                _ => self.dice.character(),
            };
            self.know(&character);
            self.send(Event::Identified(character.clone()));
            self.last = Some(character.clone());
            self.tab.who = Some(character);
            self.send(Event::Online);
        }

        fn follow(&mut self) -> bool {
            let online = self.tab.who.is_some();
            match &self.jobs.current {
                Some(Current::Starting {
                    job,
                    step: Step::Checking,
                    ..
                }) => {
                    let (id, inputs) = (job.id, self.dice.chance(2, 3).then(given));
                    self.send(Event::Checked { id, inputs });
                }
                Some(Current::Starting {
                    job,
                    step: Step::Retreating(_),
                    ..
                }) => self.send(Event::Retreated(job.id)),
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
            let lost = match self.tab.who.take() {
                Some(was) => self.dice.chance(2, 3).then_some(was),
                None => self.dice.chance(1, 3).then(|| self.dice.character()),
            };
            self.send(Event::Offline { lost });
        }

        fn step(&mut self) {
            self.tab.now += Duration::from_secs(1);
            if self.dice.chance(1, 3) && self.follow() {
                return;
            }
            match self.dice.roll(40) {
                0..=1 => {
                    let start = self.dice.chance(1, 2);
                    self.halted = !start;
                    let script = self.dice.script();
                    self.send(Event::Load { script, start });
                }
                2..=3 => {
                    let again = self.dice.chance(1, 2);
                    self.go(!self.jobs.busy(), Event::Start { again });
                }
                4..=5 => {
                    let launch = Launch {
                        entry: self.dice.script(),
                        inputs: given(),
                    };
                    self.go(!self.jobs.busy(), Event::Run(launch));
                }
                6..=9 => {
                    if let Some(id) = self.dice.recent(&self.checks) {
                        let inputs = self.dice.chance(2, 3).then(given);
                        self.send(Event::Checked { id, inputs });
                    }
                }
                10 => {
                    let asked = self.jobs.script().cloned();
                    let script = asked
                        .filter(|_| self.dice.chance(1, 2))
                        .unwrap_or_else(|| self.dice.script());
                    self.send(Event::Unasked(script));
                }
                11..=14 => {
                    if let Some(id) = self.dice.recent(&self.retreats) {
                        self.send(Event::Retreated(id));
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
                    self.know(&character);
                    self.send(Event::Identified(character));
                }
                27..=29 => self.go_offline(),
                30..=33 => self.come_online(),
                34..=36 => {
                    let (script, play) = (self.dice.script(), self.dice.chance(1, 2));
                    let next = self.dice.chance(1, 4);
                    self.halted &= !play;
                    let mut added = None;
                    self.edit("add to the list", |queue| {
                        added = Some(if next {
                            queue.add_next(script, Values::new())
                        } else {
                            queue.add(script, Values::new())
                        });
                        if play {
                            queue.play();
                        }
                    });
                    self.accepted.extend(added);
                }
                37 => {
                    self.halted &= self.jobs.queue.waiting.is_empty();
                    self.edit("play the list", Queue::play);
                }
                _ => self.tidy(),
            }
        }

        fn end_run(&mut self) {
            if self.live.pop().is_none() {
                return;
            }
            let (job, why) = match self.jobs.current.clone() {
                Some(Current::Stopping { job, why, .. }) => (job, Some(why)),
                Some(Current::Running { job, .. }) => (job, None),
                current => return self.fail(format!("a run is live under {current:?}")),
            };
            let outcome = self.dice.outcome(why.is_some());
            self.send(Event::RunEnded(outcome.clone()));
            let after = &self.jobs.current;
            let fault = match &why {
                Some(Why::Replaced { by, start: true }) => !matches!(
                    after,
                    Some(Current::Starting { job, step: Step::Checking, .. })
                        if job.script == *by && !job.listed
                ),
                Some(Why::Replaced { by, start: false }) => match after {
                    Some(Current::Loaded { script }) => script != by,
                    Some(current) => !current
                        .job()
                        .is_some_and(|next| next.listed && next.id != job.id),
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
                (1, Some(id)) => self.edit("unset inputs", |queue| queue.set_values(id, None)),
                (2, Some(id)) => self.edit("set inputs", |queue| {
                    queue.set_values(id, Some(Values::new()))
                }),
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
                Some(Current::Loaded { .. }) => "loaded",
                Some(Current::Starting { step, .. }) => match step {
                    Step::Checking => "checking inputs",
                    Step::Asking => "asking for inputs",
                    Step::Retreating(_) => "retreating before the run",
                    Step::Launching => "launching",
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
                Some(Current::Ended { leaving: true, .. }) => "retreating after the run",
                Some(Current::Ended { .. }) => "ended",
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
                let expected = u32::from(!unended.contains(id) && !self.removed.contains(id));
                if ended != expected {
                    self.fault
                        .get_or_insert(format!("{id:?} ended {ended} times, expected {expected}"));
                }
            }

            let seen = self.jobs.seen(false);
            let (can_stop, free, next) = (seen.can_stop, seen.free, seen.next.is_some());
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
            if free && (can_stop || self.jobs.busy()) {
                self.fail("the tab is free to run a script while it has one to stop");
            }
            if next && self.jobs.busy() {
                self.fail("the tab shows the next in its list over the job it holds");
            }

            if let (Some(who), Some(id)) = (self.tab.who.clone(), self.started_job()) {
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

    #[test]
    fn random_events_never_leave_a_tab_in_a_state_it_cannot_explain() {
        let mut reached = BTreeMap::new();
        let (mut runs, mut jobs) = (0, 0);
        for seed in 0..SEQUENCES {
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
            "{SEQUENCES} sequences of {HAPPENINGS} happenings, checked after each: \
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
        ] {
            let times = reached.get(stage).copied().unwrap_or(0);
            assert!(times >= 1_000, "{stage} was reached {times} times");
        }
    }
}
