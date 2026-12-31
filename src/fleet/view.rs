use std::{collections::HashMap, path::PathBuf, sync::Arc};

use chrono::NaiveTime;
use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Subscription, WeakEntity};

use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Setup, SetupId},
    },
    ids::TabId,
    schedules::{self, Planned, ScheduleDriver},
    tabs::{
        access::{PendingRuns, TabObserver, TabState, TabSummary},
        presence::{Presence, Waits},
        registry::TabRegistry,
        script_catalog::{self, ScriptCatalog},
        setup,
    },
};

#[derive(Clone, PartialEq)]
pub(crate) struct SetupView {
    pub(crate) setup: Setup,
    pub(crate) summary: Option<SharedString>,
    pub(crate) members: Vec<AccountId>,
    pub(crate) running: usize,
    pub(crate) waiting: usize,
    pub(crate) needs_you: usize,
    pub(crate) planned: Option<Planned>,
}

impl SetupView {
    pub(crate) fn read(setup: &Setup, accounts: &HashMap<AccountId, Presence>, cx: &App) -> Self {
        let mut view = Self {
            setup: setup.clone(),
            summary: summary(setup, cx),
            members: Vec::with_capacity(setup.members.len()),
            running: 0,
            waiting: 0,
            needs_you: 0,
            planned: cx
                .try_global::<ScheduleDriver>()
                .and_then(|_| schedules::planned(setup.id(), cx)),
        };
        for id in &setup.members {
            let Some(presence) = accounts.get(id) else {
                continue;
            };
            view.members.push(id.clone());
            if presence.running().is_some() {
                view.running += 1;
            } else if setup::waits(id, presence, cx) {
                view.waiting += 1;
            }
            view.needs_you += usize::from(presence.standing().needs_you());
        }
        view
    }
}

fn summary(setup: &Setup, cx: &App) -> Option<SharedString> {
    let (first, rest) = setup.queue.split_first()?;
    let first = script_catalog::name(&first.script, cx);
    Some(if rest.is_empty() {
        first
    } else {
        format!("{first} + {} more", rest.len()).into()
    })
}

#[derive(Clone, PartialEq)]
pub(crate) struct FleetSnapshot {
    pub(crate) accounts_revision: u64,
    pub(crate) accounts: HashMap<AccountId, Presence>,
    pub(crate) tabs: Vec<TabSummary>,
    pub(crate) loaded: Vec<PathBuf>,
    pub(crate) timed: bool,
    pub(crate) setups: Arc<[SetupView]>,
    pub(crate) zone: Option<&'static str>,
    pub(crate) refresh: NaiveTime,
}

impl FleetSnapshot {
    fn build(state: TabState, cx: &App) -> Self {
        let accounts = state.presences;
        let timed = accounts
            .values()
            .filter_map(Presence::script_fact)
            .any(|script| script.time.is_some());
        let store = AccountsStore::read(cx);
        let setups = store
            .setups()
            .iter()
            .map(|setup| SetupView::read(setup, &accounts, cx))
            .collect();
        Self {
            accounts_revision: store.generation(),
            accounts,
            tabs: state.tabs,
            loaded: state.loaded,
            timed,
            setups,
            zone: schedules::zone(),
            refresh: if cx.has_global::<ScheduleDriver>() {
                schedules::refresh_time(cx)
            } else {
                NaiveTime::default()
            },
        }
    }

    pub(crate) fn setup(&self, id: SetupId) -> Option<&SetupView> {
        self.setups.iter().find(|view| view.setup.id() == id)
    }

    pub(crate) fn linked_tabs(&self) -> HashMap<&AccountId, &TabSummary> {
        let mut linked = HashMap::with_capacity(self.tabs.len().min(self.accounts.len()));
        for tab in &self.tabs {
            if let Some(id) = &tab.account {
                linked.insert(id, tab);
            }
        }
        linked
    }

    pub(crate) fn presence(&self, id: &AccountId) -> Option<&Presence> {
        self.accounts.get(id)
    }
}

#[derive(Default)]
struct Fleet {
    active: Option<WeakEntity<FleetView>>,
}

impl Global for Fleet {}

pub(crate) struct FleetView {
    snapshot: Arc<FleetSnapshot>,
    pending: bool,
    activity_only: bool,
    activities: HashMap<TabId, Option<SharedString>>,
    scan: Box<dyn FnMut(&mut App) -> TabState>,
    _subscriptions: [Subscription; 5],
}

pub(crate) type FleetViewLease = Entity<FleetView>;

impl FleetView {
    pub(crate) fn lease(cx: &mut App) -> FleetViewLease {
        Self::acquire(cx, |cx| {
            let mut tabs = TabRegistry::observe(
                Self::mark,
                |id, text, cx| Self::changed(Some((id, text)), cx),
                cx,
            );
            move |cx: &mut App| TabObserver::scan(tabs.as_mut(), cx)
        })
    }

    fn acquire<S: FnMut(&mut App) -> TabState + 'static>(
        cx: &mut App,
        source: impl FnOnce(&mut App) -> S,
    ) -> FleetViewLease {
        if let Some(view) = cx
            .default_global::<Fleet>()
            .active
            .as_ref()
            .and_then(WeakEntity::upgrade)
        {
            return view;
        }
        let mut scan = source(cx);
        let snapshot = Arc::new(FleetSnapshot::build(scan(cx), cx));
        let subscriptions = [
            cx.observe_global::<AccountsStore>(Self::mark),
            cx.observe_global::<ScheduleDriver>(Self::mark),
            cx.observe_global::<ScriptCatalog>(Self::mark),
            cx.observe_global::<TabRegistry>(Self::mark),
            cx.observe_global::<PendingRuns>(Self::mark),
        ];
        let view = cx.new(|_| Self {
            snapshot,
            pending: false,
            activity_only: false,
            activities: HashMap::new(),
            scan: Box::new(scan),
            _subscriptions: subscriptions,
        });
        cx.global_mut::<Fleet>().active = Some(view.downgrade());
        view
    }

    fn mark(cx: &mut App) {
        Self::changed(None, cx);
    }

    pub(crate) fn activity_only(&self) -> bool {
        self.activity_only
    }

    fn changed(activity: Option<(TabId, Option<SharedString>)>, cx: &mut App) {
        let Some(weak) = cx.global::<Fleet>().active.clone() else {
            return;
        };
        let Some(view) = weak.upgrade() else { return };
        if view.update(cx, |view, _| {
            let activity_only = activity.is_some();
            if let Some((id, text)) = activity {
                view.activities.insert(id, text);
            }
            if view.pending {
                view.activity_only &= activity_only;
                return true;
            }
            view.activity_only = activity_only;
            view.pending = true;
            false
        }) {
            return;
        }
        cx.defer(move |cx| {
            let _ = weak.update(cx, Self::refresh);
        });
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pending = false;
        let mut changed = false;
        if self.activity_only {
            for index in 0..self.snapshot.tabs.len() {
                if self.activities.is_empty() {
                    break;
                }
                let tab = &self.snapshot.tabs[index];
                let Some(text) = self.activities.remove(&tab.id) else {
                    continue;
                };
                if tab.status.activity == text {
                    continue;
                }
                let snapshot = Arc::make_mut(&mut self.snapshot);
                let tab = &mut snapshot.tabs[index];
                tab.status.activity = text.clone();
                if let Some(id) = &tab.account
                    && let Some(
                        Presence::Open(summary) | Presence::Waiting(Waits::ToLogIn(summary)),
                    ) = snapshot.accounts.get_mut(id)
                {
                    summary.activity = text;
                }
                changed = true;
            }
            self.activity_only = self.activities.is_empty();
        }
        if !self.activity_only {
            self.activities.clear();
            let snapshot = FleetSnapshot::build((self.scan)(cx), cx);
            if *self.snapshot != snapshot {
                self.snapshot = Arc::new(snapshot);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn refresh_clock(cx: &mut App) {
        let Some(view) = cx
            .try_global::<Fleet>()
            .and_then(|fleet| fleet.active.as_ref())
            .and_then(WeakEntity::upgrade)
        else {
            return;
        };
        let zone = schedules::zone();
        let refresh = if cx.has_global::<ScheduleDriver>() {
            schedules::refresh_time(cx)
        } else {
            NaiveTime::default()
        };
        view.update(cx, |view, cx| {
            if view.snapshot.zone == zone && view.snapshot.refresh == refresh {
                return;
            }
            view.activity_only = false;
            view.refresh(cx);
        });
    }

    #[cfg(test)]
    pub(crate) fn skew_refresh_for_test(offset: chrono::TimeDelta, cx: &mut App) {
        let Some(view) = cx
            .try_global::<Fleet>()
            .and_then(|fleet| fleet.active.as_ref())
            .and_then(WeakEntity::upgrade)
        else {
            return;
        };
        view.update(cx, |view, cx| {
            let mut stale = FleetSnapshot::build((view.scan)(cx), cx);
            stale.refresh += offset;
            view.snapshot = Arc::new(stale);
        });
    }

    pub(crate) fn snapshot(&self) -> &Arc<FleetSnapshot> {
        &self.snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{self, setups::Step},
        schedules::{NextRun, ScheduleTrigger},
        settings,
        tabs::{
            jobs::ScriptPhase,
            presence::{
                Login, Waits,
                fixtures::{online, queued, signing_in},
            },
        },
    };
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn leased_view_tracks_reloads(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.update(|cx| {
            settings::init(dir.path().join("settings.json"), cx);
            accounts::install_from(dir.path(), cx);
            FleetView::lease(cx)
        });
        let before = view.read_with(cx, |view, _| view.snapshot().clone());
        cx.update(AccountsStore::reload);
        view.read_with(cx, |view, _| {
            assert!(view.snapshot().accounts_revision > before.accounts_revision);
        });
    }

    #[gpui::test]
    fn viewers_share_one_scan_per_burst_and_release_the_source_when_idle(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let scans = Rc::new(Cell::new(0));
        let changes = Rc::new(Cell::new(0));
        let burst = |cx: &mut App| {
            cx.global_mut::<AccountsStore>();
            cx.global_mut::<ScriptCatalog>();
        };
        cx.update(|cx| {
            accounts::install_from(dir.path(), cx);
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(ScriptCatalog::default());
        });
        cx.update(burst);
        assert_eq!(scans.get(), 0);
        let lease = |cx: &mut App| {
            FleetView::acquire(cx, |_| {
                let scans = scans.clone();
                move |cx: &mut App| {
                    scans.set(scans.get() + 1);
                    TabObserver::scan(None, cx)
                }
            })
        };
        let first = cx.update(lease);
        let _sub = cx.update(|cx| {
            let changes = changes.clone();
            cx.observe(&first, move |_, _| changes.set(changes.get() + 1))
        });
        let second = cx.update(FleetView::lease);
        let snapshot = |view: &FleetViewLease| view.read_with(cx, |v, _| v.snapshot().clone());
        let initial = snapshot(&first);
        assert!(Arc::ptr_eq(&initial, &snapshot(&second)));
        assert_eq!(scans.get(), 1);
        cx.update(burst);
        assert_eq!(scans.get(), 2);
        assert_eq!(changes.get(), 0);
        cx.update(|cx| {
            std::fs::write(
                dir.path().join("accounts.json"),
                r#"{"version":2,"setups":[],"accounts":[{"username":"main","name":"Main","password":"private"}]}"#,
            )
            .unwrap();
            AccountsStore::reload(cx);
            burst(cx);
        });
        assert_eq!(scans.get(), 3);
        assert_eq!(changes.get(), 1);
        assert!(second.read_with(cx, |v, _| {
            v.snapshot().accounts.contains_key(&AccountId::of("main"))
        }));
        drop(first);
        cx.update(burst);
        assert_eq!(scans.get(), 4);
        let weak = second.downgrade();
        cx.update(|cx| {
            burst(cx);
            drop(second);
        });
        cx.update(burst);
        assert!(weak.upgrade().is_none());
        assert_eq!(Rc::strong_count(&scans), 1);
        assert_eq!(scans.get(), 4);
        let _again = cx.update(lease);
        assert_eq!(scans.get(), 5);
    }

    fn write_setup(folder: &std::path::Path, usernames: &[&str], queue: Vec<Step>) -> SetupId {
        let id = SetupId::numbered(1);
        crate::accounts::write_accounts(folder, usernames);
        let members = usernames
            .iter()
            .chain(&["removed"])
            .map(|username| AccountId::of(username))
            .collect();
        let setup = Setup::new("Daily".into(), members, queue).with_id(id);
        accounts::write_setups(folder, vec![setup]);
        id
    }

    #[gpui::test]
    fn activity_follows_the_tab_and_its_account_until_a_state_change(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let account = AccountId::of("main");
        let presence = online("daily.ts", ScriptPhase::Running);
        let tab = crate::tabs::access::tab_for("main", &presence);
        let id = tab.id;
        let view = cx.update(|cx| {
            accounts::install_from(dir.path(), cx);
            settings::init(dir.path().join("settings.json"), cx);
            let presences = HashMap::from([(account.clone(), presence)]);
            FleetView::acquire(cx, |_| {
                move |_| TabState {
                    tabs: vec![tab.clone()],
                    presences: presences.clone(),
                    loaded: vec![],
                }
            })
        });
        let read =
            |cx: &gpui::TestAppContext| view.read_with(cx, |view, _| view.snapshot().clone());
        let before = read(cx);
        let activity = |step: &'static str, cx: &mut App| {
            FleetView::changed(Some((id, Some(step.into()))), cx);
        };
        cx.update(|cx| {
            activity("First", cx);
            activity("Second", cx);
        });
        let current = read(cx);
        let status = &current.tabs[0].status;
        assert_eq!(status.activity.as_deref(), Some("Second"));
        assert_eq!(current.accounts[&account].live(), Some(status));
        assert!(before.tabs[0].status.activity.is_none());
        cx.update(|cx| {
            FleetView::mark(cx);
            activity("Stale", cx);
        });
        assert!(*read(cx) == *before);
    }

    #[gpui::test]
    fn setup_counts_and_next_run_follow_the_members_live_status(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let members: [(&str, Presence); 7] = [
            ("running", online("other.ts", ScriptPhase::Running)),
            (
                "opening",
                Presence::Waiting(Waits::to_open(queued("daily.ts"))),
            ),
            ("queued", online("daily.ts", ScriptPhase::Queued)),
            ("finished", online("daily.ts", ScriptPhase::Finished)),
            ("stopped", online("daily.ts", ScriptPhase::Stopped)),
            ("asking", online("daily.ts", ScriptPhase::NeedsInput)),
            ("closed", Presence::Closed(None)),
        ];
        let usernames = members.each_ref().map(|(username, _)| *username);
        let id = write_setup(dir.path(), &usernames, vec![Step::of("daily.ts")]);
        cx.update(|cx| {
            accounts::install_from(dir.path(), cx);
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(ScheduleDriver::open(
                dir.path().join("schedules.json"),
                || "2026-12-10T12:00:00Z".parse().unwrap(),
            ));
        });
        let presences: HashMap<_, _> = members
            .into_iter()
            .map(|(username, presence)| (AccountId::of(username), presence))
            .collect();
        let shown = Rc::new(std::cell::RefCell::new(HashMap::new()));
        let lease = cx.update(|cx| {
            let shown = shown.clone();
            FleetView::acquire(cx, |_| {
                move |cx: &mut App| {
                    let mut state = TabObserver::scan(None, cx);
                    state.presences.extend(shown.borrow().clone());
                    state
                }
            })
        });
        let read = |cx: &gpui::TestAppContext| lease.read_with(cx, |v, _| v.snapshot().clone());
        let counts = |view: &SetupView| (view.running, view.waiting, view.needs_you);
        let before = read(cx);
        let setup = before.setup(id).unwrap();
        assert_eq!(setup.members, usernames.map(AccountId::of));
        assert_eq!(counts(setup), (0, 0, 0));
        assert!(setup.planned.is_none());

        *shown.borrow_mut() = presences;
        let next = "2026-12-11T05:02:00Z".parse().unwrap();
        cx.update(|cx| {
            schedules::save(
                id,
                ScheduleTrigger::every_day(schedules::local(next).time()),
                cx,
            )
            .unwrap();
        });
        let during = read(cx);
        let setup = during.setup(id).unwrap();
        assert_eq!(counts(setup), (2, 2, 1));
        assert_eq!(setup.planned.unwrap().next, Some(NextRun::At(next)));

        shown.borrow_mut().insert(
            AccountId::of("closed"),
            signing_in(Login::Failed("no server".into())),
        );
        cx.update(|cx| {
            cx.global_mut::<ScheduleDriver>();
        });
        let after = read(cx);
        let setup = after.setup(id).unwrap();
        assert_eq!(counts(setup), (2, 2, 2));
    }

    #[gpui::test]
    fn a_setup_is_summed_up_by_its_first_script_and_how_many_follow(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for (scripts, expected) in [
            (&[][..], None),
            (&["/s/hunt.ts"], Some("hunt.ts")),
            (&["/s/hunt.ts", "/s/hunt.ts"], Some("hunt.ts + 1 more")),
            (
                &["/s/hunt.ts", "/s/boss.ts", "/s/farm.ts"],
                Some("hunt.ts + 2 more"),
            ),
        ] {
            let queue = scripts.iter().map(Step::of).collect();
            let setup = Setup::new("Daily".into(), Vec::new(), queue);
            cx.update(|cx| {
                accounts::install_from(dir.path(), cx);
                assert_eq!(summary(&setup, cx).as_deref(), expected);
            });
        }
    }

    #[gpui::test]
    fn refresh_clock_rebuilds_only_when_the_clock_fact_changes(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let scans = Rc::new(std::cell::Cell::new(0usize));
        let notified = Rc::new(std::cell::Cell::new(0usize));
        cx.update(|cx| {
            accounts::install_from(dir.path(), cx);
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(ScheduleDriver::open(
                dir.path().join("schedules.json"),
                || "2026-11-01T04:00:00Z".parse().unwrap(),
            ));
        });
        let lease = cx.update(|cx| {
            let scans = scans.clone();
            let lease = FleetView::acquire(cx, |_| {
                move |cx: &mut App| {
                    scans.set(scans.get() + 1);
                    TabObserver::scan(None, cx)
                }
            });
            let notified = notified.clone();
            cx.observe(&lease, move |_, _| notified.set(notified.get() + 1))
                .detach();
            lease
        });
        assert_eq!(scans.get(), 1);

        cx.update(FleetView::refresh_clock);
        assert_eq!(scans.get(), 1);
        assert_eq!(notified.get(), 0);

        let expected = cx.read(schedules::refresh_time);
        lease.update(cx, |view, cx| {
            let mut stale = FleetSnapshot::build(TabObserver::scan(None, cx), cx);
            stale.refresh = expected + chrono::TimeDelta::hours(1);
            view.snapshot = Arc::new(stale);
        });
        cx.update(FleetView::refresh_clock);
        assert_eq!(scans.get(), 2);
        assert_eq!(notified.get(), 1);
        assert_eq!(lease.read_with(cx, |v, _| v.snapshot().refresh), expected);
    }
}
