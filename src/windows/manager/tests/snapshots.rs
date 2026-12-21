use std::sync::Arc;

use gpui::Size;

use super::*;
use crate::ruffle::net::Server;

fn waiting(name: &str) -> ScriptState {
    ScriptState::test(script(name).to_str().unwrap(), ScriptPhase::Queued, None)
}

fn shoot(
    name: &str,
    window_size: Size<gpui::Pixels>,
    scene: Scene,
    view: Option<&str>,
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static,
) {
    shoot_with(name, window_size, scene, view, |_, _| {}, act);
}

fn hover_at(x: f32, y: f32) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, owner| {
        for nudge in [0.0, 1.0] {
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: gpui::point(px(x + nudge), px(y)),
                        ..Default::default()
                    }),
                    cx,
                );
                window.refresh();
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.advance_clock(Duration::from_secs(1));
    }
}

fn click_at(x: f32, y: f32) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, owner| {
        let position = gpui::point(px(x), px(y));
        cx.update_window(owner, |_, window, cx| {
            for event in [
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
            ] {
                window.dispatch_event(event, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn shoot_with(
    name: &str,
    window_size: Size<gpui::Pixels>,
    scene: Scene,
    view: Option<&str>,
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = write_accounts(&dir, &shown_scripts());
    let view = view.map(str::to_owned);
    for written in mira_ui::snapshot_with(
        name,
        window_size,
        |window, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            cx.set_global(AccountsStore::open(path.clone()));
            init_schedules(&dir, fixed_now, cx);
            supply_catalog(cx);
            let now = Instant::now();
            let (state, started) = scene_state(scene, now, &shown_scripts());
            cx.new(|cx| {
                supply(state.presences, cx);
                let mut manager = Manager::new(cx);
                manager.recent = vec![script("daily.ts"), script("warlord.ts"), script("hunt.ts")];
                if let Some(started) = started {
                    start_run("Daily", started, &state.finished, cx);
                }
                if let Some(view) = &view {
                    manager.page = Page::Overview(Scope::Setup(id_of(view, cx)));
                }
                act(&mut manager, window, cx);
                manager
            })
        },
        interact,
    ) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn opening() -> Size<gpui::Pixels> {
    size(px(1000.0), px(600.0))
}

fn smallest() -> Size<gpui::Pixels> {
    size(px(720.0), px(420.0))
}

fn supply_catalog(cx: &mut gpui::App) {
    use crate::scripting::catalog::{CatalogEntry, ScriptSource, SourceKind};
    cx.set_global(crate::tabs::script_catalog::ScriptCatalog::default());
    let source = |name: &str| ScriptSource {
        root: shown_scripts(),
        name: name.into(),
        kind: SourceKind::Folder,
        problem: None,
    };
    let entry =
        |file: &str, name: &str, folder: Option<&str>, about: &str, tags: &[&str]| CatalogEntry {
            path: script(file),
            name: name.into(),
            description: (!about.is_empty()).then(|| about.into()),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            folder: folder.map(str::to_owned),
            source: Some(usize::from(file.ends_with(".cs"))),
        };
    crate::tabs::script_catalog::ScriptCatalog::supply(
        vec![source("My scripts"), source("Skua")],
        vec![
            entry(
                "daily.ts",
                "Daily quests",
                Some("dailies"),
                "Turns in every daily quest the account has unlocked.",
                &["daily", "quests"],
            ),
            entry(
                "warlord.ts",
                "Warlord farm",
                Some("farming"),
                "Farms Warlord medals until the bank holds the target.",
                &["farm"],
            ),
            entry(
                "hunt.ts",
                "Hunt",
                Some("farming"),
                "Hunts one monster for a drop.",
                &[],
            ),
            entry(
                "Legion.cs",
                "Legion Revenant",
                None,
                "Runs the full Legion Revenant questline.",
                &["skua", "class"],
            ),
        ],
        cx,
    );
}

fn supply_open(presences: HashMap<AccountId, Presence>, cx: &mut gpui::App) {
    let tabs = presences
        .iter()
        .filter(|(_, presence)| matches!(presence, Presence::Open(_)))
        .map(|(account, presence)| tab_for(account.as_str(), presence))
        .collect();
    supply(presences, cx);
    TabRegistry::supply_tabs(tabs, cx);
}

pub(super) fn tab_for(username: &str, presence: &Presence) -> crate::tabs::access::TabSummary {
    let Presence::Open(status) = presence else {
        panic!("{username} has no tab");
    };
    crate::tabs::access::TabSummary {
        account: Some(id(username)),
        active_dialog: None,
        queue: Arc::from([]),
        queue_paused: false,
        id: crate::ids::TabId::next(),
        setup: None,
        title: username.to_owned().into(),
        status: status.clone(),
        controls: crate::tabs::access::TabControls {
            revision: 0,
            run: true,
            replace: true,
            stop: true,
            login: false,
        },
    }
}

fn job(name: &str, phase: ScriptPhase) -> crate::tabs::script::QueuedJobSummary {
    crate::tabs::script::QueuedJobSummary {
        id: crate::tabs::queue::QueuedJobId::next(),
        script: script(name),
        script_name: name.to_owned().into(),
        phase,
        took: None,
        frozen: false,
    }
}

fn fill_log(
    log: &mut crate::tabs::script_log::ScriptLog,
    cx: &mut Context<crate::tabs::script_log::ScriptLog>,
) {
    use crate::{scripting::Level, tabs::jobs::RunEvent};
    let sink = log.sink();
    log.run(
        "daily.ts".into(),
        RunEvent::Started {
            place: Some((1, 3)),
        },
        cx,
    );
    sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
    sink.push(Level::Info, "killed 3/5 Frogzard");
    sink.push(Level::Warn, "Bank is nearly full: 4 slots left");
    log.run("daily.ts".into(), RunEvent::Interrupted, cx);
    log.run(
        "daily.ts".into(),
        RunEvent::Started {
            place: Some((1, 3)),
        },
        cx,
    );
    sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
    sink.push(Level::Info, "killed 5/5 Frogzard");
}

fn show_account(
    username: &'static str,
    tab: impl Fn(&Presence) -> crate::tabs::access::TabSummary + 'static,
) -> impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static {
    move |manager, _, cx| {
        let presence = TabRegistry::presences([id(username)], cx)
            .remove(&id(username))
            .unwrap();
        TabRegistry::supply_tabs(vec![tab(&presence)], cx);
        manager.open_page(id(username), cx);
    }
}

fn with_log(cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle) {
    cx.update_window(owner, |root, _, cx| {
        let manager = root.downcast::<Manager>().unwrap();
        let log = cx.new(|cx| {
            let mut log = crate::tabs::script_log::ScriptLog::new(cx);
            fill_log(&mut log, cx);
            log
        });
        manager.update(cx, |manager, cx| {
            manager.log.update(cx, |page, cx| page.show(Some(log), cx))
        });
    })
    .unwrap();
    cx.run_until_parked();
}

#[test]
fn snapshot_the_overview() {
    shoot(
        "manager-overview",
        opening(),
        Scene::MidRun,
        None,
        |_, _, _| {},
    );
    shoot(
        "manager-overview-min",
        smallest(),
        Scene::MidRun,
        None,
        |_, _, _| {},
    );
    shoot(
        "manager-overview-marked",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, _| manager.marked.ids.extend(["main", "alt2", "alt8"].map(id)),
    );
    shoot(
        "manager-overview-marked-min",
        smallest(),
        Scene::MidRun,
        None,
        |manager, _, _| manager.marked.ids.extend(["main", "alt2", "alt8"].map(id)),
    );
}

#[test]
fn snapshot_a_setup_before_during_and_after_a_run() {
    shoot(
        "manager-not-started",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |_, _, _| {},
    );
    shoot(
        "manager-mid-run",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |_, _, _| {},
    );
    shoot(
        "manager-mid-run-min",
        smallest(),
        Scene::MidRun,
        Some("Daily"),
        |_, _, _| {},
    );
    shoot(
        "manager-done",
        opening(),
        Scene::Done,
        Some("Daily"),
        |_, _, _| {},
    );
}

#[test]
fn snapshot_the_account_view() {
    shoot_with(
        "manager-account-prompt",
        opening(),
        Scene::MidRun,
        None,
        with_log,
        show_account("alt1", |presence| {
            let mut tab = tab_for("alt1", presence);
            tab.active_dialog = Some(Arc::new(crate::tabs::dialogs::ActiveDialog {
                reply_id: crate::scripting::DialogId(1),
                script: script("daily.ts"),
                request: crate::scripting::DialogRequest::Prompt {
                    message: "Which quest should the daily start with?".into(),
                    title: Some("Pick a quest".into()),
                    default: Some("Bounty Hunter's Drone Parts".into()),
                    placeholder: None,
                },
            }));
            tab.queue = Arc::from([
                job("daily.ts", ScriptPhase::NeedsInput),
                job("warlord.ts", ScriptPhase::Queued),
                job("hunt.ts", ScriptPhase::Queued),
            ]);
            tab
        }),
    );
    shoot_with(
        "manager-account-prompt-min",
        smallest(),
        Scene::MidRun,
        None,
        with_log,
        show_account("alt1", |presence| {
            let mut tab = tab_for("alt1", presence);
            tab.active_dialog = Some(Arc::new(crate::tabs::dialogs::ActiveDialog {
                reply_id: crate::scripting::DialogId(1),
                script: script("daily.ts"),
                request: crate::scripting::DialogRequest::Confirm {
                    message: "Sell every item tagged junk? This can't be undone in the game."
                        .into(),
                    title: None,
                    confirm: Some("Sell".into()),
                    cancel: Some("Keep".into()),
                },
            }));
            tab
        }),
    );
    shoot_with(
        "manager-account-running",
        opening(),
        Scene::MidRun,
        None,
        with_log,
        show_account("main", |presence| {
            let mut tab = tab_for("main", presence);
            tab.queue = Arc::from([
                crate::tabs::script::QueuedJobSummary {
                    took: Some(Duration::from_secs(14 * 60)),
                    ..job("warlord.ts", ScriptPhase::Finished)
                },
                job("daily.ts", ScriptPhase::Running),
                job("hunt.ts", ScriptPhase::Queued),
                job(
                    "legion-revenant-fealty-and-exalted-crown-farm.ts",
                    ScriptPhase::Queued,
                ),
            ]);
            tab
        }),
    );
    shoot_with(
        "manager-account-menu",
        opening(),
        Scene::MidRun,
        None,
        |cx, owner| {
            with_log(cx, owner);
            click_at(972.0, 178.0)(cx, owner);
        },
        show_account("main", |presence| tab_for("main", presence)),
    );
    shoot_with(
        "manager-account-failed",
        opening(),
        Scene::MidRun,
        None,
        with_log,
        show_account("alt6", |presence| tab_for("alt6", presence)),
    );
    shoot_with(
        "manager-account-login-failed",
        smallest(),
        Scene::MidRun,
        None,
        with_log,
        show_account("alt5", |presence| tab_for("alt5", presence)),
    );
    shoot(
        "manager-account-not-open",
        smallest(),
        Scene::MidRun,
        None,
        |manager, _, cx| manager.open_page(id("alt7"), cx),
    );
}

#[test]
fn snapshot_running_a_script() {
    shoot(
        "manager-run",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| manager.open_run(vec![id("alt8"), id("main")], cx),
    );
    shoot(
        "manager-run-min",
        smallest(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            manager.open_run(vec![id("alt8")], cx);
            let query = manager.run.as_ref().unwrap().picker.query.clone();
            set_text(&query, "farm", cx);
        },
    );
    shoot(
        "manager-run-empty-search",
        smallest(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            manager.open_run(vec![id("alt8")], cx);
            let query = manager.run.as_ref().unwrap().picker.query.clone();
            set_text(&query, "zzzz", cx);
        },
    );
}

#[test]
fn snapshot_editing_a_setup() {
    shoot(
        "manager-setup-edit",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |manager, _, cx| {
            let daily = id_of("Daily", cx);
            manager.edit_setup(daily, cx);
            manager.setup_form.as_mut().unwrap().cursor = Some(id("alt2"));
        },
    );
    shoot(
        "manager-setup-conflict",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, _, cx| {
            let daily = id_of("Daily", cx);
            manager.edit_setup(daily, cx);
            AccountsStore::edit_setup(daily, |setup| setup.launch.grid = !setup.launch.grid, cx)
                .unwrap();
        },
    );
    shoot(
        "manager-setup-edit-min",
        smallest(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, _, cx| manager.edit_setup(id_of("Daily", cx), cx),
    );
    shoot(
        "manager-setup-new",
        smallest(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            manager.marked.ids.extend(["main", "alt2"].map(id));
            manager.new_setup(cx);
        },
    );
    shoot(
        "manager-setup-pick-script",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, window, cx| {
            manager.edit_setup(id_of("Daily", cx), cx);
            manager.start_picking(
                super::super::setup_form::Slot::Member(id("alt2")),
                window,
                cx,
            );
        },
    );
}

#[test]
fn snapshot_every_confirmation() {
    shoot(
        "manager-dialog-stop",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |manager, _, cx| manager.stop_setup(cx),
    );
    shoot(
        "manager-dialog-run",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |manager, _, cx| {
            let targets = accounts(cx, &["alt2", "main"]);
            manager.run_now(
                targets.iter().map(Account::id).collect(),
                script("hunt.ts"),
                Some(Default::default()),
                HashMap::new(),
                cx,
            )
        },
    );
    shoot(
        "manager-dialog-start",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |manager, _, cx| {
            set_presence(
                id("main"),
                online(
                    "main",
                    "yulgar",
                    "Enter",
                    Some(ended("hunt.ts", ScriptPhase::Running, Instant::now())),
                ),
                cx,
            );
            let daily = manager.setup(cx).unwrap();
            let start = StartMode::Continue;
            let Err(Unstarted::Conflicts(conflicts)) =
                super::prepare_saved_setup(daily, start, Conflicts::Ask, cx)
            else {
                panic!("an account keeps another script");
            };
            let ask = Ask::Start {
                setup: daily.id(),
                name: daily.name.clone(),
                start,
                with: None,
                conflicts,
            };
            manager.ask(ask, cx)
        },
    );
    shoot(
        "manager-dialog-close",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            let targets = accounts(cx, &["alt2", "alt1", "alt8"]);
            manager.close(targets, cx)
        },
    );
    shoot(
        "manager-dialog-delete",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, _, cx| {
            manager.ask(
                super::Ask::Delete {
                    revision: AccountsStore::read(cx).generation(),
                    original: AccountsStore::read(cx)
                        .setup(id_of("Daily", cx))
                        .unwrap()
                        .clone(),
                },
                cx,
            )
        },
    );
    shoot(
        "manager-dialog-clear",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            manager.ask(
                super::Ask::Clear {
                    name: "alt1".into(),
                    tab: 1,
                    revision: 0,
                    waiting: 2,
                },
                cx,
            )
        },
    );
    shoot(
        "manager-dialog-account",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            let alt2 = accounts(cx, &["alt2"]).remove(0);
            cx.set_global(crate::fleet::servers::ServerDirectory::sample(vec![
                Server::sample("Twilly", 846, 1000, 59),
                Server::sample("Twig", 451, 1000, 57),
                Server::sample("Swordhaven (EU)", 172, 1000, 161),
            ]));
            manager.edit(Some(&alt2), cx)
        },
    );
}

#[test]
fn snapshot_dotnet_failure() {
    use crate::{
        packages::dotnet::RuntimeState,
        windows::dotnet::{Notice, test_runtime},
    };
    shoot_with(
        "manager-dotnet-failed",
        size(px(720.), px(420.)),
        Scene::NotStarted,
        None,
        Notice::measure,
        |manager, window, cx| {
            test_runtime(RuntimeState::Failed(
                "Couldn’t download .NET from GitHub. Check your connection: HTTP status server error (503 Service Unavailable)".into(),
            ), cx);
            manager.dotnet = Notice::watch(window, cx, |manager| &mut manager.dotnet);
        },
    );
}

#[test]
fn snapshot_every_card_state() {
    let now = Instant::now();
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let playing = |script: Option<ScriptState>| {
        Presence::Open(Summary {
            activity: script
                .as_ref()
                .filter(|script| script.shown.phase == ScriptPhase::Running)
                .map(|_| "18/50 Bone Dust".into()),
            place: Some(Place {
                server: Some("Twig".into()),
                area: Some("battleon".into()),
                cell: Some("Enter".into()),
            }),
            character: Some(Character {
                level: Some(100),
                class: Some("ArchPaladin".into()),
            }),
            ..Summary::test(Login::Online, script)
        })
    };
    let daily = |phase, at| Some(ended("daily.ts", phase, at));
    let states: Vec<(&str, Presence)> = vec![
        ("not-open", Presence::Closed(None)),
        (
            "not-open-ran-before",
            Presence::Closed(daily(ScriptPhase::Finished, minutes(120))),
        ),
        (
            "queued-to-log-in",
            Presence::Waiting(Waits::ToOpen(Some(waiting("daily.ts")))),
        ),
        ("loading", signing_in(Login::Loading(Some(46)))),
        (
            "logging-in",
            signing_in(Login::LoggingIn { attempt: 1, of: 3 }),
        ),
        (
            "logging-in-again",
            signing_in(Login::LoggingIn { attempt: 2, of: 3 }),
        ),
        (
            "retrying",
            signing_in(Login::Retrying { attempt: 2, of: 3 }),
        ),
        ("reconnecting", signing_in(Login::Reconnecting)),
        ("script-queued", playing(daily(ScriptPhase::Queued, now))),
        (
            "waiting-to-restart",
            playing(daily(ScriptPhase::Held, minutes(2))),
        ),
        ("running", playing(daily(ScriptPhase::Running, minutes(14)))),
        (
            "stopping",
            playing(daily(ScriptPhase::Stopping, minutes(14))),
        ),
        ("idle", playing(None)),
        (
            "script-loaded",
            playing(Some(ScriptState::test(
                script("daily.ts").to_str().unwrap(),
                ScriptPhase::Loaded,
                None,
            ))),
        ),
        (
            "finished-before-run",
            playing(daily(ScriptPhase::Finished, minutes(90))),
        ),
        ("stopped", playing(daily(ScriptPhase::Stopped, minutes(3)))),
        ("done", playing(daily(ScriptPhase::Finished, minutes(5)))),
        (
            "needs-input",
            playing(daily(ScriptPhase::NeedsInput, minutes(8))),
        ),
        ("choose-server", signing_in(Login::ChooseServer)),
        ("disconnected", signing_in(Login::Disconnected)),
        (
            "disconnected-held",
            Presence::Open(Summary::test(
                Login::Disconnected,
                daily(ScriptPhase::Held, minutes(2)),
            )),
        ),
        (
            "reconnecting-held",
            Presence::Open(Summary::test(
                Login::Reconnecting,
                daily(ScriptPhase::Held, minutes(2)),
            )),
        ),
        (
            "script-failed",
            playing(daily(
                ScriptPhase::Failed("couldn't join house-12345678, the room is full".into()),
                minutes(1),
            )),
        ),
        (
            "login-failed",
            signing_in(Login::Failed("login didn't reach server selection".into())),
        ),
        (
            "couldnt-start",
            signing_in(Login::Broken("the player couldn't start".into())),
        ),
        (
            "couldnt-open",
            Presence::Unopened("Couldn't read accounts.json".into()),
        ),
    ];
    let dir = std::env::temp_dir().join(format!("mira-manager-states-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("accounts.json");
    let accounts: Vec<_> = states
        .iter()
        .map(|(name, _)| {
            serde_json::json!({ "name": name, "username": name, "password": "x", "server": "Twig" })
        })
        .collect();
    let members: Vec<_> = states
        .iter()
        .map(|(name, _)| serde_json::json!({ "username": name }))
        .collect();
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "accounts": accounts,
            "setups": [{ "name": "Every state", "script": script("daily.ts"), "members": members }],
        }))
        .unwrap(),
    )
    .unwrap();
    for written in mira_ui::snapshot("manager-states", size(px(1000.0), px(1160.0)), |_, cx| {
        crate::settings::init(dir.join("settings.json"), cx);
        cx.set_global(AccountsStore::open(path.clone()));
        init_schedules(&dir, fixed_now, cx);
        let presences = states
            .iter()
            .map(|(name, presence)| (id(name), presence.clone()))
            .collect();
        cx.new(|cx| {
            supply_open(presences, cx);
            let mut manager = Manager::new(cx);
            let finished = HashMap::from([
                ((id("done"), script("daily.ts")), minutes(5)),
                ((id("finished-before-run"), script("daily.ts")), minutes(90)),
            ]);
            start_run("Every state", minutes(30), &finished, cx);
            manager.page = Page::Overview(Scope::Setup(id_of("Every state", cx)));
            manager
        })
    }) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_an_update_in_the_sidebar() {
    shoot(
        "manager-update-ready",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        |_, _, cx| {
            cx.set_global(crate::updates::UpdateController::preview(
                crate::updates::UpdateState::ready_preview(semver::Version::new(0, 2, 0)),
            ))
        },
    );
}

#[test]
fn snapshot_no_accounts_yet() {
    let dir = std::env::temp_dir().join(format!("mira-manager-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("accounts.json");
    std::fs::write(&path, r#"{ "accounts": [], "setups": [] }"#).unwrap();
    for written in mira_ui::snapshot("manager-overview-empty", smallest(), |_, cx| {
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        cx.set_global(AccountsStore::open(path.clone()));
        init_schedules(&dir, fixed_now, cx);
        cx.new(Manager::new)
    }) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_accounts_that_fail_to_load() {
    let dir = std::env::temp_dir().join(format!("mira-manager-broken-{}", std::process::id()));
    let path = dir.join("Application Support").join("accounts.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{ "accounts": [], "setups": [], }"#).unwrap();
    for written in mira_ui::snapshot(
        "manager-accounts-invalid",
        size(px(720.0), px(420.0)),
        |_, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            cx.set_global(AccountsStore::open(path.clone()));
            init_schedules(&dir, fixed_now, cx);
            cx.new(Manager::new)
        },
    ) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_stress() {
    let now = Instant::now();
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let long_script = "legion-revenant-fealty-and-exalted-crown-farm.ts";
    let playing = |class: &str, area: &str, script: Option<ScriptState>| {
        Presence::Open(Summary {
            place: Some(Place {
                server: Some("Swordhaven (EU)".into()),
                area: Some(area.to_owned().into()),
                cell: Some("Enter".into()),
            }),
            character: Some(Character {
                level: Some(100),
                class: Some(class.to_owned().into()),
            }),
            ..Summary::test(Login::Online, script)
        })
    };
    let state = |phase, at| Some(ended(long_script, phase, at));
    let states: Vec<(&str, &str, Presence)> = vec![
        (
            "The Legendary Hero Of Battleon And Beyond",
            "legendaryhero",
            playing(
                "Chrono ShadowSlayer of the Eternal Void",
                "tercessuinotlim-99999",
                state(ScriptPhase::Running, minutes(60 * 27)),
            ),
        ),
        (
            "xXx_SuperLongUsernameWithoutAnySpaces_xXx",
            "xxxsuper",
            playing(
                "Legion Revenant",
                "battleon",
                state(
                    ScriptPhase::Failed(
                        "couldn't join house-12345678, the room is full and the fallback room house-12345679 is full too".into(),
                    ),
                    minutes(1),
                ),
            ),
        ),
        (
            "a",
            "a",
            playing("Rogue", "battleon", state(ScriptPhase::NeedsInput, minutes(8))),
        ),
        (
            "Wwwwwwwwwwwwwwwwwwwwwwwwwwwwww",
            "wide",
            Presence::Waiting(Waits::ToOpen(Some(waiting(long_script)))),
        ),
        (
            "needs a server",
            "needsserver",
            signing_in(Login::ChooseServer),
        ),
        (
            "Another Extremely Long Display Name Here",
            "anotherlong",
            signing_in(Login::Failed(
                "login didn't reach server selection after three attempts and the session expired".into(),
            )),
        ),
        (
            "finished long ago",
            "finishedlong",
            Presence::Closed(state(ScriptPhase::Finished, minutes(60 * 24 * 12))),
        ),
        (
            "stopping one",
            "stoppingone",
            playing("ArchPaladin", "battleon", state(ScriptPhase::Stopping, minutes(14))),
        ),
        ("disconnected one", "disconnectedone", signing_in(Login::Disconnected)),
        ("loading", "loadingone", signing_in(Login::Loading(Some(100)))),
    ];
    let dir = std::env::temp_dir().join(format!("mira-manager-stress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("accounts.json");
    let accounts: Vec<_> = states
        .iter()
        .map(|(name, username, _)| {
            serde_json::json!({ "name": name, "username": username, "password": "x", "server": "Swordhaven (EU)" })
        })
        .collect();
    let members: Vec<_> = states
        .iter()
        .map(|(_, username, _)| serde_json::json!({ "username": username }))
        .collect();
    let long_setup = "Daily quests, weekly bosses and the seasonal event farm";
    let mut setups = vec![
        serde_json::json!({ "name": long_setup, "script": script(long_script), "members": members }),
        serde_json::json!({ "name": "No script", "members": [] }),
    ];
    for index in 0..14 {
        setups.push(serde_json::json!({
            "name": format!("Setup {index}"),
            "script": script("daily.ts"),
            "members": [{ "username": "a" }],
        }));
    }
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({ "accounts": accounts, "setups": setups })).unwrap(),
    )
    .unwrap();
    type Act = fn(&mut Manager, &mut Window, &mut Context<Manager>);
    type Case<'a> = (&'a str, (f32, f32), Option<&'a str>, Act);
    let cases: [Case; 8] = [
        (
            "stress-manager-not-started",
            (1000.0, 600.0),
            Some("Setup 0"),
            |_, _, _| {},
        ),
        (
            "stress-manager-setup",
            (1000.0, 600.0),
            Some(long_setup),
            |_, _, _| {},
        ),
        (
            "stress-manager-setup-min",
            (720.0, 420.0),
            Some(long_setup),
            |_, _, _| {},
        ),
        ("stress-manager-all-min", (720.0, 420.0), None, |_, _, _| {}),
        (
            "stress-manager-selected-min",
            (720.0, 420.0),
            Some(long_setup),
            |manager, _, _| {
                manager
                    .marked
                    .ids
                    .extend(["legendaryhero", "wide", "finishedlong", "stoppingone"].map(id));
            },
        ),
        (
            "stress-manager-edit-min",
            (720.0, 420.0),
            Some(long_setup),
            |manager, _, cx| {
                manager.edit_setup(
                    id_of(
                        "Daily quests, weekly bosses and the seasonal event farm",
                        cx,
                    ),
                    cx,
                )
            },
        ),
        (
            "stress-manager-empty-setup",
            (720.0, 420.0),
            Some("No script"),
            |_, _, _| {},
        ),
        (
            "stress-manager-account-min",
            (720.0, 420.0),
            Some(long_setup),
            |manager, _, cx| manager.open_page(id("xxxsuper"), cx),
        ),
    ];
    for (name, (w, h), view, act) in cases {
        let view = view.map(str::to_owned);
        for written in mira_ui::snapshot(name, size(px(w), px(h)), |window, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            cx.set_global(AccountsStore::open(path.clone()));
            init_schedules(&dir, fixed_now, cx);
            supply_catalog(cx);
            let presences = states
                .iter()
                .map(|(_, username, presence)| (id(username), presence.clone()))
                .collect();
            cx.new(|cx| {
                supply_open(presences, cx);
                let mut manager = Manager::new(cx);
                start_run(long_setup, minutes(60 * 30), &HashMap::new(), cx);
                if let Some(view) = &view {
                    manager.page = Page::Overview(Scope::Setup(id_of(view, cx)));
                }
                act(&mut manager, window, cx);
                manager
            })
        }) {
            assert!(written.exists());
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

const LONG_SETUP: &str = "Warlord farm and every daily quest on the alts";

fn shoot_scheduled(
    name: &str,
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("schedules.json"),
        serde_json::json!({ "setups": {
            "2": {
                "trigger": { "kind": "daily", "at": "03:00:00", "days": ["Mon", "Wed", "Fri"] },
                "through": NOW,
                "last": { "at": "2026-12-09T11:00:00Z", "result": "dotnetUnavailable" },
            },
            "1": {
                "trigger": { "kind": "reset", "days": ["Sat", "Sun"] },
                "through": NOW,
            },
        }})
        .to_string(),
    )
    .unwrap();
    shoot_with(
        name,
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        None,
        interact,
        move |manager, window, cx| {
            let farm = match AccountsStore::read(cx)
                .setups()
                .iter()
                .find(|setup| setup.name == LONG_SETUP)
            {
                Some(renamed) => renamed.id(),
                None => {
                    let farm = id_of("Warlord farm", cx);
                    AccountsStore::rename_setup(farm, LONG_SETUP, cx).unwrap();
                    farm
                }
            };
            manager.page = Page::Overview(Scope::Setup(farm));
            act(manager, window, cx);
        },
    );
}

fn edit_long_schedule(
    edit: impl Fn(&mut super::ScheduleForm, &mut gpui::App) + 'static,
) -> impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static {
    move |manager, _, cx| {
        manager.edit_schedule(id_of(LONG_SETUP, cx), cx);
        edit(manager.schedule.as_mut().unwrap(), cx);
    }
}

#[test]
fn snapshot_scheduling_a_setup() {
    shoot_scheduled(
        "manager-schedule-reset",
        |_, _| {},
        edit_long_schedule(|form, _| form.kind = Kind::Reset),
    );
    shoot_scheduled(
        "manager-schedule-time",
        |_, _| {},
        edit_long_schedule(|form, cx| {
            form.kind = Kind::Time;
            form.days = [
                chrono::Weekday::Mon,
                chrono::Weekday::Wed,
                chrono::Weekday::Fri,
            ]
            .into_iter()
            .collect();
            set_text(&form.time, "18:30", cx);
        }),
    );
    shoot_scheduled(
        "manager-schedule-error",
        |_, _| {},
        |manager, _, cx| {
            manager.edit_schedule(id_of(LONG_SETUP, cx), cx);
            let form = manager.schedule.as_mut().unwrap();
            form.kind = Kind::Time;
            let time = form.time.clone();
            set_text(&time, "25:00", cx);
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |manager, cx| manager.save_schedule(cx))
                    .unwrap();
            });
        },
    );
    shoot_scheduled(
        "manager-schedule-no-script",
        |_, _| {},
        |manager, _, cx| {
            let farm = id_of(LONG_SETUP, cx);
            AccountsStore::edit_setup(farm, |setup| setup.set_script(None), cx).unwrap();
            manager.edit_schedule(farm, cx);
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |manager, cx| manager.save_schedule(cx))
                    .unwrap();
            });
        },
    );
    shoot_scheduled(
        "manager-schedule-clash",
        |_, _| {},
        |manager, _, cx| {
            manager.edit_schedule(id_of(LONG_SETUP, cx), cx);
            let form = manager.schedule.as_mut().unwrap();
            form.kind = Kind::Reset;
            form.days = [chrono::Weekday::Sat].into_iter().collect();
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |manager, cx| manager.save_schedule(cx))
                    .unwrap();
            });
        },
    );
    shoot_scheduled(
        "manager-schedule-dotnet",
        |_, _| {},
        |manager, _, cx| {
            let farm = id_of(LONG_SETUP, cx);
            let warlord = Some(script("Warlord.cs"));
            AccountsStore::edit_setup(farm, |setup| setup.set_script(warlord), cx).unwrap();
            manager.refuse("Mira couldn’t load .NET. Quit Mira, move ~/Library/Application Support/Mira/dotnet/10.0.16 to the Trash, then retry while online to download a fresh copy.", cx);
        },
    );
    shoot_scheduled("manager-schedule-sidebar", |_, _| {}, |_, _, _| {});
}

#[test]
fn snapshot_paused_schedules() {
    let name = "manager-schedule-paused";
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("script-inputs.json"), "{").unwrap();
    std::fs::write(
        dir.join("schedules.json"),
        serde_json::json!({ "setups": { "2": after_reset() } }).to_string(),
    )
    .unwrap();
    shoot_with(
        name,
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Warlord farm"),
        hover_at(100.0, 225.0),
        |_, _, _| {},
    );
}
