use std::{
    cell::Cell,
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use super::client::Attention;
use crate::{accounts::AccountId, roster::TabId};

const GAP: Duration = Duration::from_secs(1);
const JITTER: Duration = Duration::from_millis(250);

pub(super) struct Launch {
    pub(super) account: AccountId,
    pub(super) script: Option<PathBuf>,
    pub(super) replace: bool,
    pub(super) tab: Option<TabId>,
    pub(super) attention: Attention,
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

    pub(super) fn add(&mut self, launch: Launch) {
        let Some(waiting) = self
            .waiting
            .iter_mut()
            .find(|waiting| waiting.account == launch.account)
        else {
            self.waiting.push_back(launch);
            return;
        };
        if launch.script.is_some() && launch.script == waiting.script {
            waiting.replace |= launch.replace;
        } else if launch.script.is_some() {
            waiting.script = launch.script;
            waiting.replace = launch.replace;
        }
        if launch.tab.is_none() {
            waiting.tab = None;
        }
        if launch.attention == Attention::Front {
            waiting.attention = Attention::Front;
        }
    }

    pub(super) fn remove(&mut self, account: &AccountId) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|launch| &launch.account != account);
        self.waiting.len() != before
    }

    pub(super) fn script(&self, account: &AccountId) -> Option<&PathBuf> {
        self.waiting
            .iter()
            .find(|launch| &launch.account == account)?
            .script
            .as_ref()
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
    crate::jitter::up_to(JITTER)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> AccountId {
        AccountId::of(name)
    }

    fn names(launches: &mut Launches, at: Instant) -> Option<String> {
        launches
            .take_due(at, Duration::ZERO)
            .map(|launch| launch.account.as_str().to_owned())
    }

    fn queued(name: &str, script: Option<PathBuf>, replace: bool) -> Launch {
        Launch {
            account: id(name),
            script,
            replace,
            tab: None,
            attention: Attention::Front,
        }
    }

    #[test]
    fn launches_go_one_at_a_time_in_order() {
        let start = Instant::now();
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            launches.add(queued(name, None, false));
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
        launches.add(queued("main", None, false));
        launches.add(queued("alt1", None, false));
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
        first.add(queued("main", None, false));
        second.add(queued("alt1", None, false));
        assert_eq!(names(&mut first, start).as_deref(), Some("main"));
        assert_eq!(names(&mut second, start + GAP / 2), None);
        assert_eq!(second.wait(start + GAP / 2), Some(GAP / 2));
        assert_eq!(names(&mut second, start + GAP).as_deref(), Some("alt1"));
    }

    #[test]
    fn a_second_launch_press_keeps_the_spacing() {
        let start = Instant::now();
        let mut launches = Launches::default();
        launches.add(queued("main", None, false));
        assert!(names(&mut launches, start).is_some());
        launches.add(queued("alt1", None, false));
        assert_eq!(names(&mut launches, start + GAP / 4), None);
        assert_eq!(names(&mut launches, start + GAP).as_deref(), Some("alt1"));
    }

    #[test]
    fn a_launch_asked_for_in_front_keeps_a_waiting_background_one_in_front() {
        let background = |name| Launch {
            attention: Attention::Background,
            ..queued(name, None, false)
        };
        let mut launches = Launches::default();
        launches.add(background("main"));
        launches.add(queued("main", None, false));
        launches.add(queued("alt1", None, false));
        launches.add(background("alt1"));
        launches.add(background("alt2"));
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
    fn launching_a_waiting_account_again_keeps_its_place_and_script() {
        let mut launches = Launches::default();
        launches.add(queued("main", None, false));
        launches.add(queued("alt1", Some("daily.ts".into()), false));
        launches.add(queued("alt1", None, false));
        launches.add(queued("main", Some("hunt.ts".into()), true));
        launches.add(queued("main", None, false));
        assert_eq!(launches.position(&id("main")), Some((1, 2)));
        assert_eq!(launches.position(&id("alt1")), Some((2, 2)));
        let start = Instant::now();
        let first = launches.take_due(start, Duration::ZERO).unwrap();
        assert_eq!(first.script, Some("hunt.ts".into()));
        assert!(first.replace);
        let second = launches.take_due(start + GAP, Duration::ZERO).unwrap();
        assert_eq!(second.script, Some("daily.ts".into()));
    }

    #[test]
    fn asking_for_the_same_script_again_keeps_a_pending_replace() {
        let mut launches = Launches::default();
        launches.add(queued("main", Some("b.ts".into()), true));
        launches.add(queued("main", Some("b.ts".into()), false));
        launches.add(queued("alt1", Some("a.ts".into()), true));
        launches.add(queued("alt1", Some("b.ts".into()), false));
        let start = Instant::now();
        let first = launches.take_due(start, Duration::ZERO).unwrap();
        assert!(first.replace);
        let second = launches.take_due(start + GAP, Duration::ZERO).unwrap();
        assert_eq!(second.script, Some("b.ts".into()));
        assert!(!second.replace);
    }

    #[test]
    fn a_launch_for_one_tab_may_open_another_once_a_launch_that_may_joins_it() {
        let tab = crate::roster::Roster::default().seat().tab();
        let mut launches = Launches::default();
        launches.add(Launch {
            tab: Some(tab),
            ..queued("main", None, false)
        });
        launches.add(Launch {
            tab: Some(tab),
            ..queued("main", None, false)
        });
        launches.add(Launch {
            tab: Some(tab),
            ..queued("alt1", None, false)
        });
        launches.add(queued("alt1", None, false));
        let start = Instant::now();
        assert_eq!(
            launches.take_due(start, Duration::ZERO).unwrap().tab,
            Some(tab)
        );
        assert_eq!(
            launches.take_due(start + GAP, Duration::ZERO).unwrap().tab,
            None
        );
    }

    #[test]
    fn removing_a_waiting_account_moves_the_rest_up() {
        let mut launches = Launches::default();
        for name in ["main", "alt1", "alt2"] {
            launches.add(queued(name, None, false));
        }
        assert!(launches.remove(&id("alt1")));
        assert!(!launches.remove(&id("alt1")));
        assert_eq!(launches.position(&id("alt1")), None);
        assert_eq!(launches.position(&id("alt2")), Some((2, 2)));
    }
}
