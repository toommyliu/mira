use std::{collections::HashMap, path::PathBuf, sync::Arc};

use chrono::NaiveTime;
use gpui::{App, AppContext as _, Entity, Global, SharedString, Subscription, WeakEntity};

use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Setup, SetupId},
    },
    schedules::{self, Planned, ScheduleDriver},
    settings::{self, PreferencesStore, TabHeight, TabRows},
    tabs::{
        access::{PendingRuns, TabObserver, TabState, TabSummary},
        presence::{self, MemberStatus, Presence},
        registry::TabRegistry,
        script_catalog::{self, ScriptCatalog},
        setup,
    },
};

#[derive(PartialEq)]
pub(crate) struct MemberView {
    pub(crate) presence: Presence,
    pub(crate) status: MemberStatus,
}

#[derive(PartialEq)]
pub(crate) struct SetupView {
    pub(crate) setup: Setup,
    pub(crate) summary: Option<SharedString>,
    pub(crate) members: Vec<AccountId>,
    pub(crate) running: usize,
    pub(crate) waiting: usize,
    pub(crate) done: usize,
    pub(crate) needs_you: usize,
    pub(crate) failed: bool,
    pub(crate) planned: Option<Planned>,
}

impl SetupView {
    pub(crate) fn read(setup: &Setup, accounts: &HashMap<AccountId, MemberView>, cx: &App) -> Self {
        let mut view = Self {
            setup: setup.clone(),
            summary: summary(setup, cx),
            members: Vec::with_capacity(setup.members.len()),
            running: 0,
            waiting: 0,
            done: 0,
            needs_you: 0,
            failed: false,
            planned: cx
                .try_global::<ScheduleDriver>()
                .and_then(|_| schedules::planned(setup.id(), cx)),
        };
        for id in &setup.members {
            let Some(MemberView { presence, status }) = accounts.get(id) else {
                continue;
            };
            view.members.push(id.clone());
            if presence.running().is_some() {
                view.running += 1;
            } else if setup::waits(id, presence, cx) {
                view.waiting += 1;
            }
            view.done += usize::from(*status == MemberStatus::Done);
            view.needs_you += usize::from(status.needs_you());
            view.failed |= *status == MemberStatus::Failed;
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

#[derive(Default, PartialEq)]
pub(crate) struct TabDisplaySettings {
    pub(crate) tab_rows: TabRows,
    pub(crate) tab_height: TabHeight,
}

#[derive(PartialEq)]
pub(crate) struct FleetSnapshot {
    pub(crate) display: TabDisplaySettings,
    pub(crate) accounts_revision: u64,
    pub(crate) accounts: HashMap<AccountId, MemberView>,
    pub(crate) tabs: Vec<TabSummary>,
    pub(crate) loaded: Vec<PathBuf>,
    pub(crate) timed: bool,
    pub(crate) setups: Arc<[SetupView]>,
    pub(crate) zone: Option<&'static str>,
    pub(crate) refresh: NaiveTime,
}

impl FleetSnapshot {
    fn build(state: TabState, cx: &App) -> Self {
        let accounts: HashMap<_, _> = state
            .presences
            .into_iter()
            .map(|(id, presence)| {
                let status = presence::status(&presence);
                (id, MemberView { presence, status })
            })
            .collect();
        let timed = accounts.values().any(|member| {
            match &member.presence {
                Presence::Closed(last) => last.as_ref().map(|last| &last.shown),
                other => other
                    .live()
                    .and_then(|summary| summary.script.shown.as_ref()),
            }
            .is_some_and(|script| script.since.is_some())
        });
        let store = AccountsStore::read(cx);
        let setups = store
            .setups()
            .iter()
            .map(|setup| SetupView::read(setup, &accounts, cx))
            .collect();
        Self {
            display: if cx.has_global::<PreferencesStore>() {
                TabDisplaySettings {
                    tab_rows: settings::tab_rows(cx),
                    tab_height: settings::tab_height(cx),
                }
            } else {
                TabDisplaySettings::default()
            },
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

    pub(crate) fn presence(&self, id: &AccountId) -> Option<&Presence> {
        self.accounts.get(id).map(|member| &member.presence)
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
    scan: Box<dyn FnMut(&mut App) -> TabState>,
    _subscriptions: [Subscription; 6],
}

pub(crate) type FleetViewLease = Entity<FleetView>;

impl FleetView {
    pub(crate) fn lease(cx: &mut App) -> FleetViewLease {
        Self::acquire(cx, |cx| {
            let mut tabs = TabRegistry::observe(Self::mark, |cx| Self::changed(true, cx), cx);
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
            cx.observe_global::<PreferencesStore>(Self::mark),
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
            scan: Box::new(scan),
            _subscriptions: subscriptions,
        });
        cx.global_mut::<Fleet>().active = Some(view.downgrade());
        view
    }

    fn mark(cx: &mut App) {
        Self::changed(false, cx);
    }

    pub(crate) fn activity_only(&self) -> bool {
        self.activity_only
    }

    fn changed(activity: bool, cx: &mut App) {
        let Some(weak) = cx.global::<Fleet>().active.clone() else {
            return;
        };
        let Some(view) = weak.upgrade() else { return };
        if view.update(cx, |view, _| {
            if view.pending {
                view.activity_only &= activity;
                return true;
            }
            view.activity_only = activity;
            view.pending = true;
            false
        }) {
            return;
        }
        cx.defer(move |cx| {
            let _ = weak.update(cx, |view, cx| {
                view.pending = false;
                let snapshot = FleetSnapshot::build((view.scan)(cx), cx);
                if *view.snapshot != snapshot {
                    view.snapshot = Arc::new(snapshot);
                    cx.notify();
                }
            });
        });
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
            view.pending = false;
            view.activity_only = false;
            let snapshot = FleetSnapshot::build((view.scan)(cx), cx);
            if *view.snapshot != snapshot {
                view.snapshot = Arc::new(snapshot);
                cx.notify();
            }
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
    fn leased_view_tracks_settings_and_reloads(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.update(|cx| {
            settings::init(dir.path().join("settings.json"), cx);
            accounts::install_from(dir.path(), cx);
            FleetView::lease(cx)
        });
        let before = view.read_with(cx, |view, _| view.snapshot().clone());
        let rows = before.display.tab_rows.without_activity();
        cx.update(|cx| {
            settings::set_tab_rows(rows, cx);
            settings::set_tab_height(TabHeight::Same, cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.snapshot().display.tab_rows, rows);
            assert_eq!(view.snapshot().display.tab_height, TabHeight::Same);
        });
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
                r#"{"accounts":[{"username":"main","name":"Main","password":"private"}]}"#,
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
        let accounts = usernames.iter().map(|username| {
            serde_json::json!({ "name": username, "username": username, "password": "secret" })
        });
        std::fs::write(
            folder.join("accounts.json"),
            serde_json::json!({ "accounts": accounts.collect::<Vec<_>>() }).to_string(),
        )
        .unwrap();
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
    fn setup_counts_and_next_run_follow_the_members_live_status(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let members: [(&str, Presence); 8] = [
            ("running", online("other.ts", ScriptPhase::Running)),
            (
                "opening",
                Presence::Waiting(Waits::to_open(queued("daily.ts"))),
            ),
            ("queued", online("daily.ts", ScriptPhase::Queued)),
            ("finished", online("daily.ts", ScriptPhase::Finished)),
            ("exited", online("daily.ts", ScriptPhase::Exited)),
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
        let counts = |view: &SetupView| (view.running, view.waiting, view.done, view.needs_you);
        let before = read(cx);
        let setup = before.setup(id).unwrap();
        assert_eq!(setup.members, usernames.map(AccountId::of));
        assert_eq!(counts(setup), (0, 0, 0, 0));
        assert!(setup.planned.is_none() && !setup.failed);

        *shown.borrow_mut() = presences;
        cx.update(|cx| {
            let trigger = ScheduleTrigger::every_day(schedules::default_start(cx));
            schedules::save(id, trigger, cx).unwrap();
        });
        let during = read(cx);
        let setup = during.setup(id).unwrap();
        assert_eq!(counts(setup), (2, 2, 2, 1));
        assert!(!setup.failed);
        assert_eq!(
            setup.planned.unwrap().next,
            Some(NextRun::At("2026-12-11T05:05:00Z".parse().unwrap()))
        );

        shown.borrow_mut().insert(
            AccountId::of("closed"),
            signing_in(Login::Failed("no server".into())),
        );
        cx.update(|cx| {
            cx.global_mut::<ScheduleDriver>();
        });
        let after = read(cx);
        let setup = after.setup(id).unwrap();
        assert_eq!(counts(setup), (2, 2, 2, 2));
        assert!(setup.failed);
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
