use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    mem,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use super::{client::Attention, jobs::Queue, queue::EntryId};
use crate::{accounts::AccountId, ids::TabId};

const GAP: Duration = Duration::from_secs(1);
const JITTER: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(super) enum Login {
    Tab(TabId),
    Account,
}

pub(super) struct Launch {
    pub(super) account: AccountId,
    pub(super) asked: Queue,
    login: Option<Login>,
    pub(super) attention: Attention,
}

impl Launch {
    pub(super) fn target_tab(&self) -> Option<TabId> {
        match self.login {
            Some(Login::Tab(tab)) if !self.asked.has_account_request() => Some(tab),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Pace(Rc<Cell<Option<Instant>>>);

#[derive(Default)]
pub(super) struct Launches {
    waiting: VecDeque<Launch>,
    next: Pace,
}

impl Launches {
    pub(super) fn paced(next: Pace) -> Self {
        Self {
            waiting: VecDeque::new(),
            next,
        }
    }

    pub(super) fn add(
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
                asked: Queue::default(),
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

    pub(super) fn withdraw(&mut self, account: &AccountId, id: EntryId, needs_login: bool) -> bool {
        let Some(launch) = self.waiting_mut(account) else {
            return false;
        };
        launch.asked.withdraw(id);
        if launch.login.is_none() && !needs_login && launch.asked.next().is_none() {
            self.remove(account);
        }
        true
    }

    pub(super) fn unload(&mut self, account: &AccountId) -> Queue {
        self.waiting_mut(account)
            .map_or_else(Queue::default, |launch| mem::take(&mut launch.asked))
    }

    pub(super) fn reload(&mut self, account: &AccountId, asked: Queue) -> bool {
        let Some(launch) = self.waiting_mut(account) else {
            return false;
        };
        if !asked.has_account_request() && !launch.asked.has_account_request() {
            return false;
        }
        launch.asked.take(asked);
        true
    }

    fn waiting_mut(&mut self, account: &AccountId) -> Option<&mut Launch> {
        self.waiting
            .iter_mut()
            .find(|launch| &launch.account == account)
    }

    pub(super) fn remove(&mut self, account: &AccountId) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|launch| &launch.account != account);
        self.waiting.len() != before
    }

    pub(super) fn waiting_scripts(&self) -> HashMap<&AccountId, Option<&Path>> {
        self.waiting
            .iter()
            .map(|launch| (&launch.account, launch.asked.next()))
            .collect()
    }

    pub(super) fn position(&self, account: &AccountId) -> Option<(usize, usize)> {
        let index = self
            .waiting
            .iter()
            .position(|launch| &launch.account == account)?;
        Some((index + 1, self.waiting.len()))
    }

    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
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

    pub(super) fn take_due(&mut self, now: Instant, jitter: Duration) -> Option<Launch> {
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
    pub(super) fn skip_the_gap(&mut self) {
        self.next.0.set(None);
    }
}

pub(super) fn jitter() -> Duration {
    crate::domain::auth::jitter_up_to(JITTER)
}

#[cfg(test)]
mod tests {
    use super::{super::jobs::Asked, *};
    use crate::script_inputs::Values;

    fn id(name: &str) -> AccountId {
        AccountId::of(name)
    }

    fn names(launches: &mut Launches, at: Instant) -> Option<String> {
        launches
            .take_due(at, Duration::ZERO)
            .map(|launch| launch.account.as_str().to_owned())
    }

    fn add<'a>(launches: &'a mut Launches, name: &str) -> &'a mut Queue {
        &mut launches.add(id(name), None, Attention::Front).asked
    }

    fn ask(launches: &mut Launches, name: &str, script: &str, replace: bool) {
        add(launches, name).ask(Asked {
            claim: None,
            script: script.into(),
            values: Values::new(),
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
        let pace = Pace::default();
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
        ask(&mut launches, "alt1", "daily.ts", false);
        add(&mut launches, "alt1");
        ask(&mut launches, "main", "hunt.ts", true);
        add(&mut launches, "main");
        assert_eq!(launches.position(&id("main")), Some((1, 2)));
        assert_eq!(launches.position(&id("alt1")), Some((2, 2)));
        let scripts = launches.waiting_scripts();
        assert_eq!(scripts[&id("main")], Some(Path::new("hunt.ts")));
        assert_eq!(scripts[&id("alt1")], Some(Path::new("daily.ts")));
    }

    #[test]
    fn a_waiting_account_runs_first_the_script_last_asked_to_replace() {
        let mut launches = Launches::default();
        ask(&mut launches, "main", "a.ts", false);
        ask(&mut launches, "main", "b.ts", false);
        assert_eq!(
            launches.waiting_scripts()[&id("main")],
            Some(Path::new("a.ts"))
        );
        ask(&mut launches, "main", "b.ts", true);
        assert_eq!(
            launches.waiting_scripts()[&id("main")],
            Some(Path::new("b.ts"))
        );
        ask(&mut launches, "main", "a.ts", false);
        assert_eq!(
            launches.waiting_scripts()[&id("main")],
            Some(Path::new("b.ts"))
        );
    }

    #[test]
    fn an_account_login_or_pending_script_can_open_another_tab() {
        let tab = crate::roster::Roster::default().seat().tab();
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            launches.add(id(name), Some(Login::Tab(tab)), Attention::Front);
        }
        launches.add(id("main"), Some(Login::Tab(tab)), Attention::Front);
        launches.add(id("alt1"), Some(Login::Account), Attention::Front);
        ask(&mut launches, "alt2", "daily.ts", false);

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
