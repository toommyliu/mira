use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use gpui::{App, AppContext as _, Entity, Global, SharedString, Subscription, WeakEntity};

use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Member, Setup, SetupId},
    },
    schedules::{self, Planned, ScheduleDriver},
    settings::{self, PreferencesStore, TabHeight, TabRows},
    tabs::{
        access::{TabObserver, TabState, TabSummary},
        presence::{self, MemberStatus, Presence},
        registry::TabRegistry,
        script_catalog::{self, ScriptCatalog},
        setup::{self, SetupCoordinator, StartMode},
    },
};

#[derive(PartialEq)]
pub(crate) struct MemberView {
    pub(crate) presence: Presence,
    pub(crate) status: MemberStatus,
}

#[derive(PartialEq)]
pub(crate) enum SetupScript {
    Single { path: PathBuf, name: SharedString },
    Multiple,
}

impl SetupScript {
    fn read(setup: &Setup, cx: &App) -> Option<Self> {
        let default = setup.script.as_deref()?;
        let mut scripts = setup.members.iter().map(|member| {
            member
                .assignment
                .as_ref()
                .map_or(default, |a| a.script.as_path())
        });
        let first = scripts.next().unwrap_or(default);
        Some(if scripts.all(|script| script == first) {
            Self::Single {
                path: first.to_owned(),
                name: script_catalog::name(first, cx),
            }
        } else {
            Self::Multiple
        })
    }
}

#[derive(PartialEq)]
pub(crate) struct SetupView {
    pub(crate) setup: Setup,
    pub(crate) script: Option<SetupScript>,
    pub(crate) members: Vec<AccountId>,
    pub(crate) running: usize,
    pub(crate) waiting: usize,
    pub(crate) done: HashSet<AccountId>,
    pub(crate) needs_you: usize,
    pub(crate) failed: bool,
    pub(crate) primary: Option<StartMode>,
    pub(crate) start_over: bool,
    pub(crate) started: Option<Instant>,
    pub(crate) finished: Option<Instant>,
    pub(crate) revision: Option<u64>,
    pub(crate) planned: Option<Planned>,
}

impl SetupView {
    pub(crate) fn read(setup: &Setup, accounts: &HashMap<AccountId, MemberView>, cx: &App) -> Self {
        let members: Vec<_> = setup.members.iter().map(Member::id).collect();
        let statuses = members
            .iter()
            .filter_map(|id| accounts.get(id).map(|m| m.status));
        let needs_you = statuses.clone().filter(|s| s.needs_you()).count();
        let failed = statuses.clone().any(|s| s == MemberStatus::Failed);
        let work = setup::work_of(setup, cx);
        let done = setup::setup_done(setup, cx);
        let run = setup::setup_run(setup.id(), cx);
        let started = run.map(|run| run.started);
        let complete = !done.is_empty() && done.len() == members.len();
        let finished = run
            .filter(|_| complete)
            .and_then(|run| members.iter().filter_map(|id| run.finished(id)).max());
        let primary = setup.script.as_ref().map(|_| {
            if complete {
                StartMode::Fresh
            } else {
                StartMode::Continue
            }
        });
        let revision = cx
            .try_global::<SetupCoordinator>()
            .and_then(|runs| runs.latest_request_revision(setup.id()));
        Self {
            setup: setup.clone(),
            script: SetupScript::read(setup, cx),
            start_over: started.is_some() && primary.is_some() && !members.is_empty(),
            members,
            running: work.running.len(),
            waiting: work.waiting.len(),
            done,
            needs_you,
            failed,
            primary,
            started,
            finished,
            revision,
            planned: cx
                .try_global::<ScheduleDriver>()
                .and_then(|_| schedules::planned(setup.id(), cx)),
        }
    }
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
    pub(crate) saved: Arc<[SetupView]>,
}

impl FleetSnapshot {
    fn build(state: TabState, cx: &App) -> Self {
        let accounts: HashMap<_, _> = state
            .presences
            .into_iter()
            .map(|(id, presence)| {
                let status = presence::status(&presence, false);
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
        let read = |setups: &[Setup]| -> Arc<[SetupView]> {
            setups
                .iter()
                .map(|setup| SetupView::read(setup, &accounts, cx))
                .collect()
        };
        let setups = read(store.setups());
        let saved = if std::ptr::eq(store.setups(), store.saved_setups()) {
            setups.clone()
        } else {
            read(store.saved_setups())
        };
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
            saved,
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
        SetupCoordinator::refresh_finished(cx);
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
            cx.observe_global::<SetupCoordinator>(Self::mark),
            cx.observe_global::<ScheduleDriver>(Self::mark),
            cx.observe_global::<ScriptCatalog>(Self::mark),
            cx.observe_global::<TabRegistry>(Self::mark),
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

    pub(crate) fn snapshot(&self) -> &Arc<FleetSnapshot> {
        &self.snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schedules::{NextRun, ScheduleTrigger},
        tabs::{queue::QueuedJobId, requests::MemberProgress},
    };
    use std::{cell::Cell, rc::Rc};

    #[gpui::test]
    fn leased_view_tracks_settings_and_reloads(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.update(|cx| {
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(AccountsStore::open(dir.path().join("accounts.json")));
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
            assert!(view.snapshot().accounts_revision > before.accounts_revision)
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
            cx.global_mut::<SetupCoordinator>();
            cx.global_mut::<ScriptCatalog>();
        };
        cx.update(|cx| {
            cx.set_global(AccountsStore::open(dir.path().join("accounts.json")));
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(SetupCoordinator::default());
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
                r#"{"accounts":[{"username":"main","name":"Main","password":"private"}],"setups":[]}"#,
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

    #[gpui::test]
    fn setup_progress_controls_and_next_run_follow_the_same_snapshot(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let id = SetupId::numbered(1);
        let users = ["main", "alt", "third"];
        std::fs::write(&path, serde_json::json!({
            "accounts": users.map(|username| serde_json::json!({"name":username,"username":username,"password":"secret"})),
            "setups":[{"id":1,"name":"Daily","script":"daily.ts","members":users.map(|username| serde_json::json!({"username":username}))}]
        }).to_string()).unwrap();
        cx.update(|cx| {
            cx.set_global(AccountsStore::open(path));
            settings::init(dir.path().join("settings.json"), cx);
            cx.set_global(SetupCoordinator::default());
            cx.set_global(ScheduleDriver::open(
                dir.path().join("schedules.json"),
                || "2026-12-10T12:00:00Z".parse().unwrap(),
            ));
        });
        let lease = cx.update(FleetView::lease);
        let read = |cx: &gpui::TestAppContext| lease.read_with(cx, |v, _| v.snapshot().clone());
        let before = read(cx);
        let setup = before.setup(id).unwrap();
        assert_eq!(setup.primary, Some(StartMode::Continue));
        assert!(setup.done.is_empty() && !setup.start_over);
        assert!(setup.planned.is_none());
        let now = Instant::now();
        let progress = |states: [MemberProgress; 3], cx: &mut App| {
            let (run, _) = cx.global_mut::<SetupCoordinator>().begin(
                id,
                std::path::Path::new("daily.ts"),
                true,
                now,
            );
            for (username, state) in users.into_iter().zip(states) {
                run.fixture(AccountId::of(username), state);
            }
        };
        cx.update(|cx| {
            TabRegistry::failed(AccountId::of("alt"), "unavailable".into(), cx);
            schedules::save(
                id,
                ScheduleTrigger::Reset {
                    days: Default::default(),
                },
                cx,
            )
            .unwrap();
            progress(
                [
                    MemberProgress::Finished(now),
                    MemberProgress::Waiting(QueuedJobId::next()),
                    MemberProgress::Running(QueuedJobId::next()),
                ],
                cx,
            );
        });
        let during = read(cx);
        let setup = during.setup(id).unwrap();
        assert_eq!(
            (
                setup.running,
                setup.waiting,
                setup.done.len(),
                setup.needs_you
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(setup.primary, Some(StartMode::Continue));
        assert!(setup.start_over);
        assert_eq!(
            setup.planned.unwrap().next,
            Some(NextRun::At("2026-12-11T05:02:00Z".parse().unwrap()))
        );
        cx.update(|cx| progress([MemberProgress::Finished(now); 3], cx));
        let after = read(cx);
        assert_eq!(after.setup(id).unwrap().primary, Some(StartMode::Fresh));
    }
}
