use std::collections::{BTreeMap, HashMap, HashSet};

use super::*;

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

struct Walk {
    id: RetreatId,
    script: PathBuf,
    follows_a_run: bool,
}

struct LastRun {
    outcome: Outcome,
    at: Moment,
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
    launched: HashSet<QueuedJobId>,
    bound: HashMap<QueuedJobId, AccountId>,
    checks: Vec<QueuedJobId>,
    retreats: Vec<RetreatId>,
    walks: Vec<Walk>,
    started: Option<PathBuf>,
    blocked: Vec<(PathBuf, String)>,
    asked: Option<PathBuf>,
    relogging: bool,
    did: u64,
    accepted: HashSet<QueuedJobId>,
    began: HashSet<QueuedJobId>,
    ended: HashMap<QueuedJobId, u32>,
    removed: HashSet<QueuedJobId>,
    showed: Option<(PathBuf, Option<LastRun>)>,
    supplied: u64,
    inputs: HashMap<QueuedJobId, Supplied>,
    offered: Option<Supplied>,
    replacing: Option<(PathBuf, bool)>,
    waiting: Vec<QueuedJobId>,
    halted: bool,
    list_halted: Option<&'static str>,
    asked_for: HashMap<QueuedJobId, Option<AccountId>>,
    reached: BTreeMap<&'static str, u64>,
    trail: Option<Vec<String>>,
    fault: Option<String>,
}

impl World {
    fn new(seed: u64, trace: bool) -> Self {
        let mut world = Self {
            jobs: Jobs::default(),
            tab: Tab {
                now: Moment::now(),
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

    fn end_with(&mut self, outcome: Outcome, event: JobEvent<u32>) {
        self.ending = Some(outcome);
        self.send(event);
        self.ending = None;
    }

    fn send(&mut self, event: JobEvent<u32>) {
        let who = format!("{:?}", self.who());
        if let Some(trail) = &mut self.trail {
            trail.push(format!("{event:?} as {who}"));
        }
        let ran = matches!(event, JobEvent::RunEnded(_)) && self.ran.is_some();
        let (planned, status) = (self.planned(), self.jobs.status.clone());
        let effects = self.jobs.handle(event, &self.tab);
        self.published();
        if planned != self.planned() && Arc::ptr_eq(&status, &self.jobs.status) {
            self.fail("what runs next changed without a new status");
        }
        self.carry_out(effects, ran);
    }

    fn planned(&self) -> impl PartialEq + use<> {
        let rows = self.jobs.entries();
        (rows, self.jobs.upcoming().cloned())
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

    fn add(&mut self, what: &str, add: impl FnOnce(&mut Queue, Values) -> QueuedJobId) {
        let (values, mut added) = (self.values(), None);
        let effects = self.edited(what, |queue| added = Some(add(queue, values.clone())));
        self.accepted.extend(added);
        let listed = added.map(|id| (id, Supplied::Values(values)));
        self.inputs.extend(listed);
        self.carry_out(effects, false);
    }

    fn carry_out(&mut self, effects: Vec<Effect>, ran: bool) {
        let any = |wanted: fn(&Effect) -> bool| effects.iter().any(wanted);
        let begins = any(|effect| matches!(effect, Effect::Log(_, RunEvent::Started { .. })));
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
                Effect::Log(script, RunEvent::Started { .. }) => {
                    self.started("a start");
                    let began = self.started_job();
                    self.accepted.extend(began);
                    self.began.extend(began);
                    self.started = Some(script);
                    if let (Some(id), Some(inputs)) = (began, self.offered.take()) {
                        self.inputs.entry(id).or_insert(inputs);
                    }
                }
                Effect::Log(_, RunEvent::NotRestarted) => self.reach("restart refused"),
                Effect::Log(script, RunEvent::RetreatFailed(error)) => {
                    self.blocked.push((script, error));
                }
                Effect::Log(script, RunEvent::Ended { outcome, .. }) => {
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
                            self.fail(format!("ended the walk after {script} and no run began"));
                        }
                        Some(_) => {}
                        None => {
                            self.fail(format!("recalled {walk:?}, which the player does not walk"))
                        }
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
                Effect::Return {
                    account,
                    pending_jobs,
                } => {
                    self.reach("scripts left with their account");
                    for job in pending_jobs.waiting {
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
        let Some(JobState::Starting { job, .. }) = &self.jobs.current else {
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
            let failed = JobEvent::Launched(Err(message.clone()));
            return self.end_with(Outcome::Failed { message, stack }, failed);
        }
        self.runs += 1;
        self.live.push(script);
        self.send(JobEvent::Launched(Ok(self.runs)));
    }

    fn started_job(&self) -> Option<QueuedJobId> {
        match &self.jobs.current {
            Some(
                JobState::Starting { job, .. }
                | JobState::Running { job, .. }
                | JobState::Stopping { job, .. },
            ) => Some(job.id),
            _ => None,
        }
    }

    fn know(&mut self, character: &AccountId) {
        if let Some(id) = self.started_job() {
            self.bound.entry(id).or_insert_with(|| character.clone());
        }
    }

    fn go(&mut self, started: bool, event: JobEvent<u32>) {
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
        self.send(JobEvent::Identified(character));
    }

    fn come_online(&mut self) {
        let character = match &self.expected {
            Some(last) if self.dice.chance(2, 3) => last.clone(),
            _ => self.dice.character(),
        };
        self.identify(character);
        self.tab.online = true;
        self.send(JobEvent::Online);
    }

    fn sign_in(&mut self) {
        let account = self.dice.character();
        self.tab.online = false;
        self.own(account.clone());
        self.send(JobEvent::SigningIn(account));
        if self.dice.chance(1, 2) {
            self.take();
        }
    }

    fn listed(&self, script: &Path, values: Option<&Arc<Values>>) -> Vec<QueuedJobId> {
        let waiting = self.jobs.queue.waiting.iter();
        let listed = waiting.filter(|job| job.script == script && job.values() == values);
        listed.map(|job| job.id).collect()
    }

    fn request(&mut self, replace: bool) -> JobRequest {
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
        JobRequest {
            script,
            values: values.unwrap_or_else(|| self.values().into()),
            preset: None,
            replace,
        }
    }

    fn ask(&mut self) {
        let replace = self.dice.chance(1, 2);
        let request = self.request(replace);
        let (script, values) = (request.script.clone(), request.values.clone());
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
            queue.enqueue_request(request);
            let listed = queue
                .waiting
                .iter()
                .filter(|job| job.script == script && job.values() == Some(&values));
            after = listed.map(|job| job.id).collect();
        });
        let expected = before.len() + 1;
        if after.len() != expected {
            let (script, listed) = (script.display(), after.len());
            self.fail(format!(
                "{script} was asked for and waits {listed} times, expected {expected}"
            ));
        }
        for id in after.iter().filter(|id| !before.contains(id)) {
            self.accepted.insert(*id);
            self.inputs.insert(*id, Supplied::Values((*values).clone()));
            self.asked_for.insert(*id, self.expected.clone());
        }
        self.carry_out(effects, false);
    }

    fn take(&mut self) {
        let mut carried = Queue::default();
        for _ in 0..=self.dice.roll(2) {
            let replace = self.dice.chance(1, 3);
            carried.enqueue_request(self.request(replace));
        }
        let arriving = carried.waiting.clone();
        if arriving
            .iter()
            .any(|job| !self.listed(&job.script, job.values()).is_empty())
        {
            self.reach("a launch carried a script that waits");
        }
        let mut expected: HashSet<_> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
        expected.extend(arriving.iter().map(|job| job.id));
        let mut after = HashSet::new();
        self.played();
        let effects = self.edited("take a launch's list", |queue| {
            queue.take(carried);
            after = queue.waiting.iter().map(|job| job.id).collect();
        });
        if after != expected {
            self.fail(format!(
                "{after:?} wait after a launch arrived, expected {expected:?}"
            ));
        }
        for job in arriving {
            self.accepted.insert(job.id);
            self.inputs
                .extend(job.supplied().map(|inputs| (job.id, inputs)));
            self.asked_for.insert(job.id, self.expected.clone());
        }
        self.carry_out(effects, false);
    }

    fn batch(&mut self) {
        let steps: Vec<_> = (0..=self.dice.roll(2))
            .map(|_| ResolvedStep {
                script: self.dice.script(),
                values: self.values().into(),
                preset: None,
            })
            .collect();
        let replace = self.dice.chance(1, 2);
        if let Some(trail) = &mut self.trail {
            trail.push(format!("batch {steps:?}, replacing {replace}"));
        }
        let before: Vec<_> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
        self.played();
        let effects = if replace {
            if self.jobs.busy() {
                self.reach("a batch replaced a script");
            }
            self.removed.extend(&before);
            self.jobs.batch(BatchMode::Replace, &steps, &self.tab)
        } else {
            self.jobs.batch(BatchMode::Enqueue, &steps, &self.tab)
        };
        self.published();
        let current = self.jobs.current.as_ref().and_then(JobState::job);
        let listed: Vec<_> = current
            .into_iter()
            .chain(&self.jobs.queue.waiting)
            .skip_while(|job| job.values() != Some(&steps[0].values))
            .cloned()
            .collect();
        let expected: Vec<_> = steps.iter().map(|step| Some(&step.values)).collect();
        if listed.iter().map(Job::values).collect::<Vec<_>>() != expected {
            self.fail(format!(
                "a batch of {steps:?} left {listed:?} at the end of the list"
            ));
        }
        for job in listed {
            self.accepted.insert(job.id);
            self.inputs
                .extend(job.supplied().map(|inputs| (job.id, inputs)));
            self.asked_for.insert(job.id, self.expected.clone());
        }
        self.carry_out(effects, false);
    }

    fn follow(&mut self) -> bool {
        let online = self.tab.online;
        match &self.jobs.current {
            Some(JobState::Starting {
                job,
                step: StartStep::Checking { .. },
                ..
            }) => self.answer_check(job.id),
            Some(JobState::Starting {
                step: StartStep::Retreating { walk, .. },
                ..
            }) => self.arrive(*walk),
            Some(JobState::Stopping { .. }) => self.end_run(),
            Some(JobState::Held {
                until: ResumeCondition::Online,
                ..
            }) if !online => self.come_online(),
            Some(JobState::Held {
                until: ResumeCondition::Dropped,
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
        self.send(JobEvent::Offline { lost });
    }

    fn played(&mut self) {
        (self.halted, self.list_halted) = (false, None);
    }

    fn answer_check(&mut self, id: QueuedJobId) {
        let inputs = self
            .dice
            .chance(2, 3)
            .then(|| Supplied::Values(self.values()));
        self.offered = inputs.clone();
        self.send(JobEvent::Checked { id, inputs });
        if self.jobs.input_job() == Some(id) {
            self.asked = self.jobs.script().cloned();
        }
    }

    fn arrive(&mut self, walk: RetreatId) {
        let failed = self.dice.chance(1, 6).then(|| "blocked".to_owned());
        let arrived = JobEvent::Retreated {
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
        self.tab.now.pass(Duration::from_secs(1), Duration::ZERO);
        (self.ran, self.unlaunched, self.offered) = (None, false, None);
        self.steps += 1;
        if self.steps.is_multiple_of(5) {
            self.jobs.ask(!self.jobs.asked);
            self.published();
        }
        if self.dice.chance(1, 3) && self.follow() {
            return;
        }
        match self.dice.roll(48) {
            0..=1 => {
                let start = self.dice.chance(1, 2);
                self.halted = !start;
                let script = self.dice.script();
                let load = JobEvent::Load {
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
                self.go(!self.jobs.busy(), JobEvent::Start { again });
            }
            4..=5 => {
                let launch = Launch {
                    entry: self.dice.script(),
                    inputs: Supplied::Values(self.values()),
                };
                self.asked.take_if(|asked| *asked == launch.entry);
                self.offered = Some(launch.inputs.clone());
                self.go(!self.jobs.busy(), JobEvent::Run(launch));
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
                self.send(JobEvent::Unasked(script));
            }
            11..=14 => {
                if let Some(walk) = self.dice.recent(&self.retreats) {
                    self.arrive(walk);
                }
            }
            15..=19 => self.end_run(),
            20..=21 => {
                self.halted = true;
                self.send(JobEvent::Stop);
            }
            22 => self.send(JobEvent::Skip),
            23..=25 => {
                let run = match &self.jobs.current {
                    Some(JobState::Running { since, .. }) if self.dice.chance(3, 4) => {
                        since.awake()
                    }
                    _ => self.tab.now.awake(),
                };
                let action = if self.dice.chance(1, 2) {
                    WatchdogAction::Restart
                } else {
                    WatchdogAction::Relogin
                };
                let fired = Fired {
                    run,
                    trigger: WatchdogTrigger::Stalled,
                    action,
                    minutes: 15,
                };
                self.send(JobEvent::Watchdog { fired, action });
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
            43..=45 => self.batch(),
            _ => self.tidy(),
        }
    }

    fn end_run(&mut self) {
        let Some(script) = self.live.pop() else {
            return;
        };
        let (job, why) = match self.jobs.current.clone() {
            Some(JobState::Stopping { job, why, .. }) => (job, Some(why)),
            Some(JobState::Running { job, .. }) => (job, None),
            current => return self.fail(format!("a run is live under {current:?}")),
        };
        let outcome = self.dice.outcome(why.is_some());
        let left = matches!(outcome, Outcome::Exited { logout, close_tab } if logout || close_tab);
        if left {
            if self.jobs.queue.playing && !self.jobs.queue.waiting.is_empty() {
                self.reach("list halted by a script that left");
            }
            self.list_halted = Some("a script logged out or closed its tab");
        }
        if let Some(StopReason::Replaced { by, start }) = &why {
            self.replacing = Some((by.clone(), *start != OnLoad::Idle));
        }
        self.ran = (!left).then_some(script);
        self.end_with(outcome.clone(), JobEvent::RunEnded(outcome.clone()));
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
            Some(StopReason::Replaced {
                by,
                start: OnLoad::Check,
            }) => !matches!(
                after,
                Some(JobState::Starting { job, step: StartStep::Checking { .. }, .. })
                    if job.script == *by && !job.listed()
            ),
            Some(StopReason::Replaced {
                by,
                start: OnLoad::Idle,
            }) => match after {
                Some(JobState::Loaded { script }) => script != by,
                Some(current) => !current
                    .job()
                    .is_some_and(|next| next.listed() && next.id != job.id),
                None => true,
            },
            Some(StopReason::Watchdog(_) | StopReason::ConnectionLost)
                if outcome == Outcome::Stopped =>
            {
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
        let waiting: Vec<QueuedJobId> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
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

    fn unended(&self) -> Vec<QueuedJobId> {
        let current = match &self.jobs.current {
            Some(JobState::Held { job, .. }) => Some(job.id),
            _ => self.started_job(),
        };
        let waiting = self.jobs.queue.waiting.iter().map(|job| job.id);
        waiting.chain(current).collect()
    }

    fn stage(&self) -> &'static str {
        match &self.jobs.current {
            None => "nothing loaded",
            Some(JobState::Disabled { .. }) => "disabled",
            Some(JobState::Loaded { .. }) => "loaded",
            Some(JobState::Starting { step, .. }) => match step {
                StartStep::Checking { .. } => "checking inputs",
                StartStep::Asking { .. } => "asking for inputs",
                StartStep::Retreating { .. } => "retreating before the run",
                StartStep::Launching { .. } => "launching",
            },
            Some(JobState::Running { .. }) => "running",
            Some(JobState::Stopping { why, .. }) => match why {
                StopReason::User => "stopping for the person",
                StopReason::Skipped => "stopping to skip",
                StopReason::Schedule => "stopping for a schedule",
                StopReason::Replaced { .. } => "stopping for another file",
                StopReason::Watchdog(_) => "stopping for the watchdog",
                StopReason::ConnectionLost => "stopping for a lost connection",
                StopReason::CharacterChanged => "stopping for another character",
            },
            Some(JobState::Held { until, .. }) => match until {
                ResumeCondition::Online => "held until online",
                ResumeCondition::Dropped => "held until the relog drops",
                ResumeCondition::Switching(_) => "held until the player reopens",
            },
            Some(JobState::Ended(_)) if self.jobs.leaving.is_some() => "retreating after the run",
            Some(JobState::Ended(_)) => "ended",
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
            Some(JobState::Starting {
                job,
                step: StartStep::Asking { .. },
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

        let held = matches!(self.jobs.current, Some(JobState::Held { .. }));
        if held && self.tab.online && !self.relogging {
            self.fail("a script waits to restart on an online tab that was not asked to relog");
        }

        let status = self.jobs.status.clone();
        let begun = |id| self.began.contains(&id);
        let stopped = |since| {
            self.jobs.script().cloned().map(|entry| ScriptSummary {
                entry,
                phase: ScriptPhase::Stopped,
                since,
            })
        };
        let showed = self.showed.as_ref().and_then(|(script, last)| {
            let last = last.as_ref()?;
            Some(ScriptSummary {
                entry: script.clone(),
                phase: ScriptPhase::ended(&last.outcome),
                since: Some(last.at),
            })
        });
        let expected = match &self.jobs.current {
            _ if self.started_job().is_some_and(begun) => stopped(None),
            Some(JobState::Held { since, .. }) => stopped(Some(*since)),
            _ => showed,
        };
        let leaves = status.left.clone();
        if leaves != expected {
            let fault = format!("a tab closed now would leave {leaves:?}, not {expected:?}");
            self.fail(fault);
        }

        if let (Some(JobState::Ended(_)), Some((script, Some(last)))) =
            (&self.jobs.current, &self.showed)
        {
            let tab = Tab {
                safe: false,
                ..self.tab
            };
            let effects = self
                .jobs
                .clone()
                .handle(JobEvent::Start { again: true }, &tab);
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

        let entries = self.jobs.entries();
        let ids = (0..).map_while(|index| self.jobs.id_at(index));
        if !ids.eq(entries.iter().map(|job| job.id)) {
            self.fail("queue navigation and displayed rows disagree on job order");
        }
        let unfinished = entries
            .iter()
            .filter(|job| !matches!(job.state, QueueState::Ended { .. }))
            .count();
        if self.jobs.unfinished_count() != unfinished {
            self.fail("queue badge disagrees with the unfinished rows");
        }
        let waiting = entries
            .iter()
            .enumerate()
            .filter(|(_, job)| job.waiting())
            .map(|(index, job)| (index, job.id, job.script.as_path()));
        if !self.jobs.waiting_rows().eq(waiting) {
            self.fail("waiting jobs disagree with their positions in the queue");
        }

        let waiting: Vec<QueuedJobId> = self.jobs.queue.waiting.iter().map(|job| job.id).collect();
        let before = std::mem::replace(&mut self.waiting, waiting);
        let taken = |id: &QueuedJobId| !self.waiting.contains(id) && !self.removed.contains(id);
        if let Some(why) = self.list_halted
            && before.iter().any(taken)
        {
            self.fail(format!("a list entry started after {why}"));
        }

        let can_stop = status.can_stop;
        let mut stopped = self.jobs.clone();
        let effects = stopped.handle(JobEvent::Stop, &self.tab);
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
            Some(JobState::Starting { .. } | JobState::Running { .. } | JobState::Held { .. })
        );
        if going && !can_stop {
            self.fail("a job is going and cannot be stopped");
        }
        let other = Launch {
            entry: "other.ts".into(),
            inputs: Supplied::Values(Values::new()),
        };
        let mut run = self.jobs.clone();
        run.handle(JobEvent::Run(other), &self.tab);
        let starts = matches!(
            &run.current,
            Some(JobState::Starting { job, .. }) if job.script == Path::new("other.ts")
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
            replaced.handle(JobEvent::RunEnded(Outcome::Stopped), &self.tab);
        }
        let replaces = matches!(
            &replaced.current,
            Some(JobState::Starting { job, .. }) if job.script == Path::new("other.ts")
        );
        if !replaces || replaced.queue.playing {
            let playing = replaced.queue.playing;
            self.fail(format!(
                "loading another script to start starts it: {replaces}, and leaves the list \
                 playing: {playing}"
            ));
        }
        let mut settled = self.jobs.clone();
        if matches!(settled.current, Some(JobState::Stopping { .. })) {
            settled.handle(JobEvent::RunEnded(Outcome::Stopped), &self.tab);
        }
        let busy_with = |jobs: &Jobs<u32>| {
            let job = jobs.current.as_ref().and_then(JobState::job);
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
        again.handle(JobEvent::Start { again: true }, &self.tab);
        let restarts = again.current != self.jobs.current
            && matches!(
                (&again.current, &status.shown),
                (Some(JobState::Starting { job, .. }), Some(shown)) if job.script == shown.entry
            );
        let failed = matches!(
            (&self.jobs.current, &self.showed),
            (Some(JobState::Ended(_)), Some((_, Some(last))))
                if matches!(last.outcome, Outcome::Failed { .. } | Outcome::Killed(_))
        );
        let queued = waits(&self.jobs) && !self.jobs.busy();
        let retries = restarts && failed && !queued;
        if status.can_retry != retries {
            let can_retry = status.can_retry;
            self.fail(format!(
                "can retry is {can_retry}, the shown script failed: {}, and starting it \
                 again starts it: {restarts}",
                failed && !queued
            ));
        }
        if queued {
            let next = &self.jobs.queue.waiting[0];
            let phase = match self.inputs.get(&next.id) {
                Some(_) => ScriptPhase::Queued,
                None => ScriptPhase::NeedsInput,
            };
            if status.shown.as_ref().map(|s| (&s.entry, &s.phase)) != Some((&next.script, &phase)) {
                self.fail("the tab does not show the next script and whether it needs inputs");
            }
        }

        if let (Some(who), Some(id)) = (self.who().cloned(), self.started_job()) {
            let first = self.bound.entry(id).or_insert_with(|| who.clone());
            if *first != who && matches!(self.jobs.current, Some(JobState::Running { .. })) {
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
        "a batch replaced a script",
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
    run_sequences(2_000);
}

#[test]
#[ignore = "fifty times the default run"]
fn fifty_times_as_many_random_events_never_leave_a_tab_in_a_state_it_cannot_explain() {
    run_sequences(100_000);
}
