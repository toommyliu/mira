mod batch;
mod randomized;
mod reconnect;
mod resume;
mod transitions;
mod watchdog;

use super::*;
use crate::automation::watchdog::WatchdogTrigger;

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

fn load(script: &str, start: bool) -> JobEvent<u32> {
    JobEvent::Load {
        script: script.into(),
        start,
    }
}

impl Scene {
    fn offline() -> Self {
        Self {
            jobs: Jobs::default(),
            tab: Tab {
                now: ScriptTimestamp::now(),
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

    fn send(&mut self, event: JobEvent<u32>) {
        self.tab.now.instant += Duration::from_secs(1);
        self.tab.now.unix_ms += 1_000;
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
                    self.send(JobEvent::Launched(Err("no thread".into())));
                }
                Effect::Launch(launch) => {
                    self.launches.push(launch);
                    self.runs += 1;
                    self.send(JobEvent::Launched(Ok(self.runs)));
                }
                Effect::Log(script, logged) => {
                    let what = match logged {
                        RunEvent::Started { place: None } => "started".to_owned(),
                        RunEvent::Started {
                            place: Some((at, of)),
                        } => format!("started {at} of {of}"),
                        RunEvent::Ended { outcome, .. } => format!("ended {outcome:?}"),
                        RunEvent::Watchdog { .. } => "watchdog".to_owned(),
                        other => format!("{other:?}"),
                    };
                    self.log.push(format!("{} {what}", script.display()));
                }
                effect => self.done.push(effect),
            }
        }
    }

    fn come_online(&mut self, who: &str) {
        self.send(JobEvent::Identified(AccountId::of(who)));
        self.tab.online = true;
        self.send(JobEvent::Online);
    }

    fn go_offline(&mut self) {
        self.tab.online = false;
        self.send(JobEvent::Offline { lost: false });
    }

    fn lose_connection(&mut self) {
        self.tab.online = false;
        self.send(JobEvent::Offline { lost: true });
    }

    fn run(&mut self, script: &str) {
        self.send(JobEvent::Run(launch(script)));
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
        self.send(JobEvent::RunEnded(outcome));
    }

    fn watchdog(&mut self, action: WatchdogAction) {
        let run = self.jobs.status.watched.unwrap_or(self.tab.now.instant);
        self.fire(run, action);
    }

    fn fire(&mut self, run: Instant, action: WatchdogAction) {
        let fired = Fired {
            run,
            trigger: WatchdogTrigger::Stalled,
            action,
            minutes: 15,
        };
        self.send(JobEvent::Watchdog { fired, action });
    }

    fn checking(&self) -> QueuedJobId {
        let check = self.done.iter().rev().find_map(|effect| match effect {
            Effect::Check { id, .. } => Some(*id),
            _ => None,
        });
        check.expect("the tab asked to check a script's inputs")
    }

    fn answer_check(&mut self, inputs: Option<Supplied>) {
        let id = self.checking();
        self.send(JobEvent::Checked { id, inputs });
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
        self.send(JobEvent::Retreated { walk, failed: None });
    }

    fn arrive(&mut self) {
        self.answer(self.walk());
    }

    fn shows(&self) -> Option<(&str, ScriptPhase)> {
        let shown = self.jobs.status.shown.as_ref()?;
        Some((shown.entry.to_str()?, shown.phase.clone()))
    }

    fn ran(&self) -> Vec<(&str, Supplied)> {
        self.launches
            .iter()
            .map(|launch| (launch.entry.to_str().unwrap(), launch.inputs.clone()))
            .collect()
    }

    fn since(&self) -> Option<ScriptTimestamp> {
        self.jobs.status.shown.as_ref()?.since
    }

    fn can_stop(&self) -> bool {
        self.jobs.status.can_stop
    }

    fn rows(&self) -> Vec<String> {
        let row = |entry: QueuedJob| {
            let state = match entry.state {
                QueueState::Waiting => "waiting",
                QueueState::Underway(ScriptPhase::Held) => "held",
                QueueState::Underway(_) => "running",
                QueueState::Ended { .. } => "ended",
            };
            format!("{} {state}", entry.script.display())
        };
        self.jobs.entries().into_iter().map(row).collect()
    }
}

fn given() -> Supplied {
    Supplied::Values(Values::new())
}

fn kills(count: u32) -> Values {
    let mut values = Values::new();
    values.insert("kills".into(), count.into());
    values
}

fn request(script: &str, count: u32, replace: bool) -> JobRequest {
    JobRequest {
        script: script.into(),
        values: kills(count).into(),
        preset: None,
        replace,
    }
}

fn waiting(queue: &Queue) -> Vec<(&str, Option<Values>)> {
    let listed = |job: &Job| match &job.inputs {
        JobInputs::Listed(values) => values.as_deref().cloned(),
        _ => None,
    };
    queue
        .waiting
        .iter()
        .map(|job| (job.script.to_str().unwrap(), listed(job)))
        .collect()
}
