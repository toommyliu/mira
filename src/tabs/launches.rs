use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    mem,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use super::{
    jobs::Queue,
    queue::QueuedJobId,
    resume::{CapturedWork, RestoredWork},
};
use crate::{accounts::AccountId, ids::TabId};

const GAP: Duration = Duration::from_secs(1);
const JITTER: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Attention {
    Front,
    Background,
}

impl Attention {
    pub(crate) fn selects_new_tab(self, open_tabs: usize) -> bool {
        self == Attention::Front || open_tabs == 0
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Login {
    Tab(TabId),
    Account,
}

pub(crate) struct Launch {
    pub(crate) account: AccountId,
    pub(crate) pending_jobs: Queue,
    pub(crate) restored: Option<RestoredWork>,
    login: Option<Login>,
    pub(crate) attention: Attention,
}

impl Launch {
    pub(crate) fn target_tab(&self) -> Option<TabId> {
        match self.login {
            Some(Login::Tab(tab))
                if self.restored.is_none() && !self.pending_jobs.has_account_request() =>
            {
                Some(tab)
            }
            _ => None,
        }
    }

    pub(super) fn drop_restored(&mut self) -> bool {
        self.restored = None;
        self.login.is_some() || self.pending_jobs.next().is_some()
    }

    pub(super) fn jobs(&self) -> impl Iterator<Item = (QueuedJobId, &Path)> {
        let restored = self.restored.iter().flat_map(RestoredWork::jobs);
        restored.chain(self.pending_jobs.jobs())
    }

    pub(super) fn capture(&self) -> CapturedWork {
        let pending = self.pending_jobs.capture();
        match &self.restored {
            Some(restored) => restored.capture().followed_by(pending),
            None => pending,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct LoginPacer(Rc<Cell<Option<Instant>>>);

#[derive(Default)]
pub(crate) struct Launches {
    waiting: VecDeque<Launch>,
    next: LoginPacer,
}

impl Launches {
    pub(crate) fn paced(next: LoginPacer) -> Self {
        Self {
            waiting: VecDeque::new(),
            next,
        }
    }

    pub(crate) fn add(
        &mut self,
        account: AccountId,
        login: Option<Login>,
        attention: Attention,
    ) -> &mut Launch {
        let waiting = self
            .waiting
            .iter()
            .position(|launch| launch.account == account);
        let at = waiting.unwrap_or_else(|| {
            self.waiting.push_back(Launch {
                account,
                pending_jobs: Queue::default(),
                restored: None,
                login,
                attention,
            });
            self.waiting.len() - 1
        });
        let launch = &mut self.waiting[at];
        if login.is_some() && !matches!(launch.login, Some(Login::Account)) {
            launch.login = login;
        }
        if attention == Attention::Front {
            launch.attention = Attention::Front;
        }
        launch
    }

    pub(crate) fn unload(&mut self, account: &AccountId) -> Queue {
        self.waiting_mut(account)
            .map_or_else(Queue::default, |launch| mem::take(&mut launch.pending_jobs))
    }

    pub(crate) fn take_restored(&mut self, account: &AccountId) -> Option<RestoredWork> {
        self.waiting_mut(account)?.restored.take()
    }

    pub(super) fn stop_restored(&mut self, ids: &HashSet<QueuedJobId>) -> bool {
        let mut changed = false;
        self.waiting.retain_mut(|launch| {
            if !launch
                .restored
                .as_ref()
                .is_some_and(|work| work.jobs().any(|(id, _)| ids.contains(&id)))
            {
                return true;
            }
            changed = true;
            launch.drop_restored()
        });
        changed
    }

    pub(crate) fn reload(&mut self, account: &AccountId, pending_jobs: Queue) -> bool {
        let Some(launch) = self.waiting_mut(account) else {
            return false;
        };
        if !pending_jobs.has_account_request() && !launch.pending_jobs.has_account_request() {
            return false;
        }
        launch.pending_jobs.take(pending_jobs);
        true
    }

    fn waiting_mut(&mut self, account: &AccountId) -> Option<&mut Launch> {
        self.waiting
            .iter_mut()
            .find(|launch| &launch.account == account)
    }

    pub(crate) fn take(&mut self, account: &AccountId) -> Option<Launch> {
        let (at, _) = self.position(account)?;
        self.waiting.remove(at - 1)
    }

    pub(crate) fn join(&mut self, launch: Launch) {
        self.waiting.push_back(launch);
    }

    pub(crate) fn remove(&mut self, account: &AccountId) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|launch| &launch.account != account);
        self.waiting.len() != before
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub(crate) fn accounts(&self) -> impl Iterator<Item = &AccountId> {
        self.waiting.iter().map(|launch| &launch.account)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Launch> {
        self.waiting.iter()
    }

    pub(crate) fn by_account(&self) -> HashMap<&AccountId, &Launch> {
        self.waiting
            .iter()
            .map(|launch| (&launch.account, launch))
            .collect()
    }

    pub(crate) fn position(&self, account: &AccountId) -> Option<(usize, usize)> {
        let index = self
            .waiting
            .iter()
            .position(|launch| &launch.account == account)?;
        Some((index + 1, self.waiting.len()))
    }

    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        if self.waiting.is_empty() {
            return None;
        }
        Some(
            self.next
                .0
                .get()
                .map_or(Duration::ZERO, |next| next.saturating_duration_since(now)),
        )
    }

    pub(crate) fn take_due(&mut self, now: Instant, jitter: Duration) -> Option<Launch> {
        if self.next.0.get().is_some_and(|next| now < next) {
            return None;
        }
        let launch = self.waiting.pop_front()?;
        self.next.0.set(Some(now + GAP + jitter));
        Some(launch)
    }
}

#[cfg(test)]
impl Launches {
    pub(crate) fn skip_the_gap(&mut self) {
        self.next.0.set(None);
    }
}

pub(crate) fn jitter() -> Duration {
    crate::domain::auth::jitter_up_to(JITTER)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        super::jobs::{BatchMode, JobRequest, ResolvedStep},
        *,
    };

    fn id(name: &str) -> AccountId {
        AccountId::of(name)
    }

    fn names(launches: &mut Launches, at: Instant) -> Option<String> {
        launches
            .take_due(at, Duration::ZERO)
            .map(|launch| launch.account.as_str().to_owned())
    }

    fn add<'a>(launches: &'a mut Launches, name: &str) -> &'a mut Queue {
        &mut launches.add(id(name), None, Attention::Front).pending_jobs
    }

    fn enqueue_request(launches: &mut Launches, name: &str, script: &str, replace: bool) {
        add(launches, name).enqueue_request(JobRequest {
            script: script.into(),
            values: Default::default(),
            preset: None,
            replace,
        });
    }

    #[test]
    fn launches_go_one_at_a_time_in_order() {
        let start = Instant::now();
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            add(&mut launches, name);
        }
        assert_eq!(names(&mut launches, start).as_deref(), Some("main"));
        assert_eq!(names(&mut launches, start + GAP / 2), None);
        assert_eq!(launches.wait(start + GAP / 2), Some(GAP / 2));
        assert_eq!(names(&mut launches, start + GAP).as_deref(), Some("alt1"));
        assert_eq!(
            names(&mut launches, start + GAP * 2).as_deref(),
            Some("alt2")
        );
        assert_eq!(launches.wait(start + GAP * 2), None);
    }

    #[test]
    fn jitter_pushes_the_next_launch_back() {
        let start = Instant::now();
        let mut launches = Launches::default();
        add(&mut launches, "main");
        add(&mut launches, "alt1");
        let jitter = Duration::from_millis(700);
        assert!(launches.take_due(start, jitter).is_some());
        assert!(launches.take_due(start + GAP, Duration::ZERO).is_none());
        assert!(
            launches
                .take_due(start + GAP + jitter, Duration::ZERO)
                .is_some()
        );
    }

    #[test]
    fn queues_sharing_a_pace_take_turns() {
        let start = Instant::now();
        let pace = LoginPacer::default();
        let mut first = Launches::paced(pace.clone());
        let mut second = Launches::paced(pace);
        add(&mut first, "main");
        add(&mut second, "alt1");
        assert_eq!(names(&mut first, start).as_deref(), Some("main"));
        assert_eq!(names(&mut second, start + GAP / 2), None);
        assert_eq!(second.wait(start + GAP / 2), Some(GAP / 2));
        assert_eq!(names(&mut second, start + GAP).as_deref(), Some("alt1"));
    }

    #[test]
    fn a_second_launch_press_keeps_the_spacing() {
        let start = Instant::now();
        let mut launches = Launches::default();
        add(&mut launches, "main");
        assert!(names(&mut launches, start).is_some());
        add(&mut launches, "alt1");
        assert_eq!(names(&mut launches, start + GAP / 4), None);
        assert_eq!(names(&mut launches, start + GAP).as_deref(), Some("alt1"));
    }

    #[test]
    fn a_launch_asked_for_in_front_keeps_a_waiting_background_one_in_front() {
        let mut launches = Launches::default();
        let asks = [
            ("main", Attention::Background),
            ("main", Attention::Front),
            ("alt1", Attention::Front),
            ("alt1", Attention::Background),
            ("alt2", Attention::Background),
        ];
        for (name, attention) in asks {
            launches.add(id(name), None, attention);
        }
        let start = Instant::now();
        let attention: Vec<_> = (0..3)
            .map(|step| {
                launches
                    .take_due(start + GAP * step, Duration::ZERO)
                    .unwrap()
                    .attention
            })
            .collect();
        assert_eq!(
            attention,
            [Attention::Front, Attention::Front, Attention::Background]
        );
    }

    #[test]
    fn launching_a_waiting_account_again_keeps_its_place_and_scripts() {
        let mut launches = Launches::default();
        add(&mut launches, "main");
        enqueue_request(&mut launches, "alt1", "daily.ts", false);
        add(&mut launches, "alt1");
        enqueue_request(&mut launches, "main", "hunt.ts", true);
        add(&mut launches, "main");
        assert_eq!(launches.position(&id("main")), Some((1, 2)));
        assert_eq!(launches.position(&id("alt1")), Some((2, 2)));
        let queues = launches.by_account();
        assert_eq!(
            queues[&id("main")].pending_jobs.next(),
            Some(Path::new("hunt.ts"))
        );
        assert_eq!(
            queues[&id("alt1")].pending_jobs.next(),
            Some(Path::new("daily.ts"))
        );
    }

    #[test]
    fn a_waiting_account_runs_first_the_script_last_asked_to_replace() {
        let mut launches = Launches::default();
        enqueue_request(&mut launches, "main", "a.ts", false);
        enqueue_request(&mut launches, "main", "b.ts", false);
        assert_eq!(
            launches.by_account()[&id("main")].pending_jobs.next(),
            Some(Path::new("a.ts"))
        );
        enqueue_request(&mut launches, "main", "b.ts", true);
        assert_eq!(
            launches.by_account()[&id("main")].pending_jobs.next(),
            Some(Path::new("b.ts"))
        );
        enqueue_request(&mut launches, "main", "a.ts", false);
        assert_eq!(
            launches.by_account()[&id("main")].pending_jobs.next(),
            Some(Path::new("b.ts"))
        );
    }

    #[test]
    fn a_batch_for_a_waiting_account_keeps_its_place_and_adds_or_replaces_scripts() {
        let steps = |scripts: &[&str]| -> Vec<_> {
            scripts
                .iter()
                .map(|script| ResolvedStep {
                    script: script.into(),
                    values: Default::default(),
                    preset: None,
                })
                .collect()
        };
        let mut launches = Launches::default();
        enqueue_request(&mut launches, "main", "own.ts", false);
        add(&mut launches, "alt1");
        add(&mut launches, "main").batch(BatchMode::Enqueue, &steps(&["a.ts", "b.ts"]));
        add(&mut launches, "alt1").batch(BatchMode::Enqueue, &steps(&["a.ts"]));
        assert_eq!(launches.position(&id("main")), Some((1, 2)));
        let next = |launches: &Launches| {
            let mut next: Vec<_> = launches
                .by_account()
                .into_values()
                .map(|launch| launch.pending_jobs.next().unwrap().to_owned())
                .collect();
            next.sort();
            next
        };
        assert_eq!(next(&launches), [Path::new("a.ts"), Path::new("own.ts")]);

        add(&mut launches, "main").batch(BatchMode::Replace, &steps(&["c.ts", "d.ts"]));
        assert_eq!(launches.position(&id("main")), Some((1, 2)));
        assert_eq!(next(&launches), [Path::new("a.ts"), Path::new("c.ts")]);
    }

    #[test]
    fn an_account_login_or_pending_script_can_open_another_tab() {
        let tab = crate::domain::roster::Roster::default().seat().tab();
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            launches.add(id(name), Some(Login::Tab(tab)), Attention::Front);
        }
        launches.add(id("main"), Some(Login::Tab(tab)), Attention::Front);
        launches.add(id("alt1"), Some(Login::Account), Attention::Front);
        enqueue_request(&mut launches, "alt2", "daily.ts", false);

        let start = Instant::now();
        let targets = [0, 1, 2].map(|step| {
            launches
                .take_due(start + GAP * step, Duration::ZERO)
                .unwrap()
                .target_tab()
        });
        assert_eq!(targets, [Some(tab), None, None]);
    }

    #[test]
    fn removing_a_waiting_account_moves_the_rest_up() {
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            add(&mut launches, name);
        }
        assert!(launches.remove(&id("alt1")));
        assert!(!launches.remove(&id("alt1")));
        assert_eq!(launches.position(&id("alt1")), None);
        assert_eq!(launches.position(&id("alt2")), Some((2, 2)));
    }
}
