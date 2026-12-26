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
    write_accounts(&dir, &shown_scripts());
    let view = view.map(str::to_owned);
    for written in mira_ui::snapshot_with(
        name,
        window_size,
        |window, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            crate::accounts::install_from(&dir, cx);
            init_schedules(&dir, fixed_now, cx);
            let presences = scene_presences(scene, Instant::now(), &shown_scripts());
            cx.new(|cx| {
                supply(presences, cx);
                let mut manager = Manager::new(cx);
                manager.recent = vec![script("daily.ts"), script("warlord.ts"), script("hunt.ts")];
                if let Some(view) = &view {
                    manager.view = View::Setup(id_of(view, cx));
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
            manager.dotnet = Some(Notice::watch(window, cx, |manager| &mut manager.dotnet));
        },
    );
}

#[test]
fn snapshot_restarting_scripts() {
    use crate::windows::{LaunchNotice, dotnet::Notice};
    shoot_with(
        "manager-restart-unreadable",
        size(px(720.), px(420.)),
        Scene::NotStarted,
        None,
        Notice::measure,
        |manager, window, cx| {
            let title = "Mira couldn't read the list of scripts to restart.";
            LaunchNotice::failed(title, None, cx);
            manager.dotnet = Some(Notice::watch(window, cx, |manager| &mut manager.dotnet));
        },
    );
}

#[test]
fn snapshot_a_setup_before_during_and_after_a_run() {
    shoot_with(
        "manager-not-started",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        hover_at(910.0, 62.0),
        |_, _, _| {},
    );
    shoot(
        "manager-mid-run",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |_, _, _| {},
    );
    shoot_with(
        "manager-start-menu",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        click_at(975.0, 62.0),
        |manager, _, cx| manager.set_launch(id_of("Daily", cx), |launch| launch.grid = true, cx),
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
fn snapshot_manager_hover_states() {
    shoot_with(
        "manager-hover-card",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(330.0, 150.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-account-script",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        None,
        hover_at(262.0, 134.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-error",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(270.0, 249.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-two-actions",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(700.0, 222.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-long-name",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(600.0, 350.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-setup",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(100.0, 162.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-hover-setup-path",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        hover_at(175.0, 136.0),
        |manager, _, cx| {
            let path = PathBuf::from("/Volumes/Shared/Scripts/farming/daily.ts");
            manager.set_script(id_of("Daily", cx), Some(path), cx);
            manager.set_script(id_of("Warlord farm", cx), None, cx);
        },
    );
    shoot_with(
        "manager-setup-actions",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        None,
        |cx, owner| {
            let (x, y) = (184.0, 115.0);
            hover_at(x, y)(cx, owner);
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position: gpui::point(px(x), px(y)),
                        button: gpui::MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .unwrap();
            cx.run_until_parked();
            cx.advance_clock(Duration::from_secs(1));
        },
        |_, _, _| {},
    );
    shoot_with(
        "manager-clear-search",
        opening(),
        Scene::MidRun,
        None,
        hover_at(975.0, 18.0),
        |manager, window, cx| {
            manager.search.update(cx, |search, cx| {
                search.set_text("main", cx);
                search.focus_handle(cx).focus(window, cx);
            });
        },
    );
}

#[test]
fn snapshot_editing_a_setup() {
    shoot(
        "manager-edit-no-script",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        |manager, window, cx| {
            let daily = id_of("Daily", cx);
            manager.set_script(daily, None, cx);
            manager.edit_setup(daily, window, cx);
        },
    );
    shoot(
        "manager-edit",
        opening(),
        Scene::MidRun,
        None,
        |manager, window, cx| {
            manager.view = View::Setup(id_of("Daily", cx));
            manager.cursor = Some(id("main"));
            manager.checked.insert(id("main"));
            manager.edit_setup(id_of("Daily", cx), window, cx)
        },
    );
}

#[test]
fn snapshot_a_selection_at_opening_and_minimum_size() {
    let select = |manager: &mut Manager, _: &mut Window, _: &mut Context<Manager>| {
        manager.checked.extend(["main", "alt2", "alt8"].map(id));
    };
    shoot("manager-selected", opening(), Scene::MidRun, None, select);
    shoot(
        "manager-selected-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        None,
        select,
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
                &[],
                Default::default(),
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
            let ask = Ask::Start {
                setup: id_of("Daily", cx),
                name: "Daily".into(),
                busy: BusyMembers::test(&["main", "alt2"]),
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
                    setup: id_of("Daily", cx),
                    name: "Daily".into(),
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
    shoot_with(
        "manager-server-menu",
        opening(),
        Scene::MidRun,
        None,
        click_at(500.0, 373.0),
        |manager, _, cx| {
            let alt2 = accounts(cx, &["alt2"]).remove(0);
            let mut members = Server::sample("Sir Ver", 1000, 1000, 240);
            members.members = true;
            let mut offline = Server::sample("Galanoth", 0, 1000, 0);
            offline.online = false;
            offline.ping = None;
            cx.set_global(crate::fleet::servers::ServerDirectory::sample(vec![
                Server::sample("Twilly", 846, 1000, 59),
                Server::sample("Twig", 451, 1000, 57),
                Server::sample("Swordhaven (EU)", 172, 1000, 161),
                members,
                offline,
                Server::sample("Artix", 990, 1000, 61),
                Server::sample("Alteon", 8, 1000, 63),
                Server::sample("Espada", 54, 1000, 60),
                Server::sample("Gravelyn", 120, 1000, 64),
                Server::sample("Safiria", 77, 1000, 58),
                Server::sample("Sepulchure", 301, 1000, 62),
                Server::sample("Yorumi", 412, 1000, 1204),
            ]));
            manager.edit(Some(&alt2), cx)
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
            Presence::Waiting(Waits::to_open(waiting("daily.ts"))),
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
        ("logged-out", signing_in(Login::LoggedOut)),
        (
            "gave-up",
            signing_in(Login::Disconnected(Relogin::GaveUp(
                "no server list".into(),
            ))),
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
        (
            "disconnected-relogin-on",
            Presence::Open(Summary::test(
                Login::Disconnected(Relogin::On),
                daily(ScriptPhase::Held, minutes(2)),
            )),
        ),
        (
            "disconnected-held",
            Presence::Open(Summary::test(
                Login::Disconnected(Relogin::Off),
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
    shoot_states("manager-states", size(px(1000.0), px(1272.0)), states);
}

fn shoot_states(name: &str, window_size: Size<gpui::Pixels>, states: Vec<(&str, Presence)>) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let accounts: Vec<_> = states
        .iter()
        .map(|(name, _)| {
            serde_json::json!({
                "name": name,
                "username": name.replace(' ', ""),
                "password": "x",
                "server": "Twig",
            })
        })
        .collect();
    std::fs::write(
        dir.join("accounts.json"),
        serde_json::json!({ "accounts": accounts }).to_string(),
    )
    .unwrap();
    let every_state = Setup::new(
        "Every state".into(),
        states
            .iter()
            .map(|(name, _)| id(&name.replace(' ', "")))
            .collect(),
        vec![Step::of(script("daily.ts"))],
    );
    crate::accounts::write_setups(&dir, vec![every_state]);
    for written in mira_ui::snapshot(name, window_size, |_, cx| {
        crate::settings::init(dir.join("settings.json"), cx);
        crate::accounts::install_from(&dir, cx);
        init_schedules(&dir, fixed_now, cx);
        let presences = states
            .iter()
            .map(|(name, presence)| (id(&name.replace(' ', "")), presence.clone()))
            .collect();
        cx.new(|cx| {
            supply(presences, cx);
            let mut manager = Manager::new(cx);
            manager.view = View::Setup(id_of("Every state", cx));
            manager
        })
    }) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_redacted_accounts() {
    let dir = std::env::temp_dir().join(format!("mira-manager-redacted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let accounts = [("Canary Main", "canarymain"), ("Canary Alt", "canaryalt")];
    std::fs::write(
        dir.join("accounts.json"),
        serde_json::json!({
            "accounts": accounts.map(|(name, username)| serde_json::json!({
                "name": name,
                "username": username,
                "password": "x",
                "server": "Twig",
            })),
        })
        .to_string(),
    )
    .unwrap();
    crate::accounts::write_setups(
        &dir,
        vec![Setup::new(
            "Canary Setup".into(),
            accounts.map(|(_, username)| id(username)).to_vec(),
            vec![Step::of(script("daily.ts"))],
        )],
    );
    let online = Presence::Open(Summary {
        place: Some(Place {
            server: Some("Artix".into()),
            area: Some("battleon-4242".into()),
            cell: Some("Enter".into()),
        }),
        ..Summary::test(Login::Online, None)
    });
    for written in mira_ui::snapshot("manager-redacted", opening(), |_, cx| {
        crate::settings::init(dir.join("settings.json"), cx);
        crate::settings::set_redact(true, cx);
        crate::accounts::install_from(&dir, cx);
        init_schedules(&dir, fixed_now, cx);
        let presences = accounts
            .iter()
            .take(1)
            .map(|(_, username)| (id(username), online.clone()))
            .collect();
        let manager = cx.new(|cx| {
            supply(presences, cx);
            Manager::new(cx)
        });
        manager.update(cx, |manager, cx| {
            let fleet = manager.fleet.read(cx).snapshot().clone();
            let cards = manager.cards(&fleet, Instant::now(), cx);
            let real_names: Vec<_> = cards
                .iter()
                .map(|(account, _)| account.name.as_str())
                .collect();
            assert_eq!(real_names, ["Canary Main", "Canary Alt"]);
            assert!(
                cards
                    .iter()
                    .all(|(account, _)| account.server.as_deref() == Some("Twig"))
            );
            let display_names: Vec<_> = cards
                .iter()
                .map(|(account, _)| {
                    crate::windows::redacted::account_name(&account.id(), account.name.clone(), cx)
                        .to_string()
                })
                .collect();
            assert_eq!(display_names, ["Account 1", "Account 2"]);
            let shown = format!(
                "{:?}",
                cards.iter().map(|(_, card)| card).collect::<Vec<_>>()
            );
            assert!(!shown.to_lowercase().contains("canary"), "{shown}");
            assert!(!shown.contains("4242"), "{shown}");
            assert!(shown.contains("Artix · battleon"), "{shown}");
            assert!(shown.contains("Twig"), "{shown}");
            let found = |query: &str, cx: &mut Context<Manager>| {
                set_text(&manager.search, query, cx);
                manager
                    .shown(cx)
                    .iter()
                    .map(Account::id)
                    .collect::<Vec<_>>()
            };
            assert_eq!(found("canary", cx), []);
            assert_eq!(found("4242", cx), []);
            assert_eq!(found("Account 1", cx), [id("canarymain")]);
            assert_eq!(found("artix", cx), [id("canarymain")]);
            set_text(&manager.search, "", cx);
        });
        manager
    }) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_cards_with_scripts_queued() {
    use crate::windows::account_card::tests::with_queue;
    let now = Instant::now();
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let ended = |name: &str, phase, at| Some(ended(name, phase, minutes(at)));
    let playing = |script| online("main", "battleon", "Enter", script);
    let signed_out = |login, script| Presence::Open(Summary::test(login, script));
    let long = "legion-revenant-fealty-and-exalted-crown-farm.ts";
    let farming = Presence::Open(Summary {
        activity: Some("18/50 Bone Dust".into()),
        ..playing(ended("daily.ts", ScriptPhase::Running, 14))
            .live()
            .unwrap()
            .clone()
    });
    let states = vec![
        ("running", with_queue(farming, 2, true)),
        (
            "running, queue paused",
            with_queue(playing(ended(long, ScriptPhase::Running, 95)), 12, false),
        ),
        ("paused, no script", with_queue(playing(None), 2, false)),
        (
            "paused after finishing",
            with_queue(
                playing(ended("daily.ts", ScriptPhase::Finished, 20)),
                3,
                false,
            ),
        ),
        (
            "waiting to open",
            with_queue(
                Presence::Waiting(Waits::to_open(waiting("daily.ts"))),
                3,
                true,
            ),
        ),
        (
            "queued",
            with_queue(playing(ended(long, ScriptPhase::Queued, 0)), 4, true),
        ),
        (
            "needs input",
            with_queue(
                playing(ended("daily.ts", ScriptPhase::NeedsInput, 8)),
                2,
                true,
            ),
        ),
        (
            "failed, queue paused",
            with_queue(
                playing(ended(
                    long,
                    ScriptPhase::Failed("couldn't join house-12345678, the room is full".into()),
                    1,
                )),
                2,
                false,
            ),
        ),
        (
            "loading",
            with_queue(
                signed_out(Login::Loading(Some(46)), Some(waiting("daily.ts"))),
                3,
                true,
            ),
        ),
        (
            "disconnected",
            with_queue(
                signed_out(
                    Login::Disconnected(Relogin::Off),
                    ended("daily.ts", ScriptPhase::Held, 2),
                ),
                2,
                true,
            ),
        ),
    ];
    shoot_states(
        "manager-queues-min",
        size(px(720.0), px(680.0)),
        states.clone(),
    );
    shoot_states("manager-queues", opening(), states);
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
fn snapshot_accounts_that_fail_to_load() {
    let dir = std::env::temp_dir().join(format!("mira-manager-broken-{}", std::process::id()));
    let path = dir.join("Application Support").join("accounts.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{ "accounts": [], }"#).unwrap();
    for written in mira_ui::snapshot(
        "manager-accounts-invalid",
        size(px(720.0), px(420.0)),
        |_, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            crate::accounts::install_from(path.parent().unwrap(), cx);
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
            Presence::Waiting(Waits::to_open(waiting(long_script))),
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
        ("disconnected one", "disconnectedone", signing_in(Login::Disconnected(Relogin::Off))),
        ("loading", "loadingone", signing_in(Login::Loading(Some(100)))),
    ];
    let dir = std::env::temp_dir().join(format!("mira-manager-stress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let accounts: Vec<_> = states
        .iter()
        .map(|(name, username, _)| {
            serde_json::json!({ "name": name, "username": username, "password": "x", "server": "Swordhaven (EU)" })
        })
        .collect();
    std::fs::write(
        dir.join("accounts.json"),
        serde_json::json!({ "accounts": accounts }).to_string(),
    )
    .unwrap();
    let long_setup = "Daily quests, weekly bosses and the seasonal event farm";
    let members = states.iter().map(|(_, username, _)| id(username)).collect();
    let long_queue = [long_script, "daily.ts", "hunt.ts"].map(|name| Step::of(script(name)));
    let mut setups = vec![
        Setup::new(long_setup.into(), members, long_queue.into()),
        Setup::new("No script".into(), Vec::new(), Vec::new()),
    ];
    for index in 0..14 {
        setups.push(Setup::new(
            format!("Setup {index}"),
            vec![id("a")],
            vec![Step::of(script("daily.ts"))],
        ));
    }
    crate::accounts::write_setups(&dir, setups);
    type Act = fn(&mut Manager, &mut Window, &mut Context<Manager>);
    type Case = (&'static str, (f32, f32), Option<&'static str>, Act);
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
                    .checked
                    .extend(["legendaryhero", "xxxsuper", "a", "wide"].map(id));
            },
        ),
        (
            "stress-manager-edit-min",
            (720.0, 420.0),
            Some(long_setup),
            |manager, window, cx| {
                manager.edit_setup(
                    id_of(
                        "Daily quests, weekly bosses and the seasonal event farm",
                        cx,
                    ),
                    window,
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
            "stress-manager-search-none",
            (720.0, 420.0),
            None,
            |manager, _, cx| {
                manager
                    .search
                    .update(cx, |search, cx| search.set_text("zzzz", cx));
            },
        ),
    ];
    for (name, (w, h), view, act) in cases {
        let view = view.map(str::to_owned);
        for written in mira_ui::snapshot(name, size(px(w), px(h)), |window, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("script-inputs.json"), cx);
            crate::accounts::install_from(&dir, cx);
            init_schedules(&dir, fixed_now, cx);
            let presences = states
                .iter()
                .map(|(_, username, presence)| (id(username), presence.clone()))
                .collect();
            cx.new(|cx| {
                supply(presences, cx);
                let mut manager = Manager::new(cx);
                if let Some(view) = &view {
                    manager.view = View::Setup(id_of(view, cx));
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
            (schedule_key(SetupId::numbered(2))): {
                "trigger": { "at": "03:00:00", "days": ["Mon", "Wed", "Fri"] },
                "through": NOW,
                "last": { "at": "2026-12-09T11:00:00Z", "result": "dotnetUnavailable" },
            },
            (schedule_key(SetupId::numbered(1))): {
                "trigger": { "at": "21:05:00", "days": ["Sat", "Sun"] },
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
            let farm = SetupId::numbered(2);
            AccountsStore::rename_setup(farm, LONG_SETUP, cx).unwrap();
            manager.view = View::Setup(farm);
            act(manager, window, cx);
        },
    );
}

#[test]
fn snapshot_scheduling_a_setup() {
    shoot(
        "manager-schedule-new",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        |manager, _, cx| manager.edit_schedule(id_of("Daily", cx), cx),
    );
    shoot_scheduled(
        "manager-schedule-time",
        |_, _| {},
        |manager, _, cx| manager.edit_schedule(id_of(LONG_SETUP, cx), cx),
    );
    shoot_scheduled(
        "manager-schedule-error",
        |_, _| {},
        |manager, _, cx| {
            manager.edit_schedule(id_of(LONG_SETUP, cx), cx);
            let form = manager.schedule.as_mut().unwrap();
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
            manager.set_script(farm, None, cx);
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
            set_text(&form.time, "21:05", cx);
            form.days = [chrono::Weekday::Sat].into_iter().collect();
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |manager, cx| manager.save_schedule(cx))
                    .unwrap();
            });
        },
    );
    shoot_scheduled(
        "manager-schedule-start-menu",
        click_at(705.0, 62.0),
        |_, _, _| {},
    );
    shoot_scheduled(
        "manager-schedule-hover-card",
        hover_at(100.0, 165.0),
        |manager, _, cx| manager.set_script(id_of(LONG_SETUP, cx), Some(script("Warlord.cs")), cx),
    );
    shoot_scheduled(
        "manager-schedule-dotnet",
        |_, _| {},
        |manager, _, cx| {
            manager.set_script(id_of(LONG_SETUP, cx), Some(script("Warlord.cs")), cx);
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
        serde_json::json!({ "setups": { (schedule_key(SetupId::numbered(2))): due_schedule() } })
            .to_string(),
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

#[test]
fn snapshot_a_setup_with_several_scripts() {
    fn edit_steps(manager: &mut Manager, window: &mut Window, cx: &mut Context<Manager>) {
        let id = SetupId::numbered(1);
        crate::script_inputs::edit(&script("daily.ts"), cx, |inputs| {
            if inputs.presets.is_empty() {
                inputs.create("Weekly restock for daily quests", kills(500));
                inputs.create("Weekly restock for daily merges", kills(600));
            }
        });
        let preset = crate::script_inputs::inputs(&script("daily.ts"), cx)
            .unwrap()
            .selected_preset_id;
        manager.change_setup(id, cx, |setup| {
            setup.queue = vec![
                Step {
                    script: script("daily.ts"),
                    preset,
                },
                Step::of(script("hunt.ts")),
                Step::of(script("daily.ts")),
            ];
        });
        manager.edit_setup(id, window, cx);
    }

    shoot(
        "manager-steps",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        |manager, window, cx| {
            edit_steps(manager, window, cx);
            manager.finish_edit(window, cx);
        },
    );
    shoot(
        "manager-edit-steps",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        edit_steps,
    );
    shoot(
        "manager-edit-steps-min",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        edit_steps,
    );
    shoot(
        "manager-dialog-change-script",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, window, cx| {
            edit_steps(manager, window, cx);
            let id = SetupId::numbered(1);
            manager.change_script(&step_at(id, 0, cx), script("hunt.ts"), cx);
            assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
        },
    );
}

#[test]
fn snapshot_a_long_queue_being_edited() {
    const LONG_SCRIPT: &str = "legion-revenant-fealty-and-exalted-crown-farm-for-every-alt.ts";
    fn edit_long_queue(manager: &mut Manager, window: &mut Window, cx: &mut Context<Manager>) {
        let id = SetupId::numbered(1);
        for (name, preset) in [
            (LONG_SCRIPT, "Exalted Crown for the last alts"),
            ("daily.ts", "Weekly restock for daily quests"),
        ] {
            crate::script_inputs::edit(&script(name), cx, |inputs| {
                if inputs.presets.is_empty() {
                    inputs.create(preset, kills(500));
                }
            });
        }
        let step = |name: &str, cx: &gpui::App| Step {
            preset: crate::script_inputs::inputs(&script(name), cx)
                .and_then(|inputs| inputs.selected_preset_id),
            script: script(name),
        };
        let queue = vec![
            step("daily.ts", cx),
            step(LONG_SCRIPT, cx),
            Step {
                preset: Some(uuid::Uuid::from_u128(7)),
                script: script("hunt.ts"),
            },
            Step::of(script(LONG_SCRIPT)),
            Step::of(script("daily.ts")),
            Step::of(script("warlord.ts")),
            step("daily.ts", cx),
            Step {
                preset: Some(uuid::Uuid::from_u128(8)),
                script: script(LONG_SCRIPT),
            },
        ];
        manager.change_setup(id, cx, |setup| setup.queue = queue);
        manager.edit_setup(id, window, cx);
    }

    let minimum = size(px(720.0), px(420.0));
    for (name, window_size) in [
        ("manager-edit-long-queue", opening()),
        ("manager-edit-long-queue-min", minimum),
    ] {
        shoot(
            name,
            window_size,
            Scene::NotStarted,
            Some("Daily"),
            edit_long_queue,
        );
    }
    shoot_with(
        "manager-edit-long-queue-end-min",
        minimum,
        Scene::NotStarted,
        Some("Daily"),
        |cx, owner| {
            cx.run_until_parked();
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(px(400.0), px(200.0)),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-500.0))),
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .unwrap();
            cx.run_until_parked();
        },
        edit_long_queue,
    );
    shoot_with(
        "manager-edit-long-queue-dragging-min",
        minimum,
        Scene::NotStarted,
        Some("Daily"),
        |cx, owner| {
            let left = gpui::MouseButton::Left;
            let slide = |y| {
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: gpui::point(px(226.0), px(y)),
                    pressed_button: Some(left),
                    ..Default::default()
                })
            };
            let press = gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position: gpui::point(px(226.0), px(156.0)),
                button: left,
                click_count: 1,
                ..Default::default()
            });
            cx.run_until_parked();
            assert!(!cx.update(|cx| cx.has_active_drag()));
            for event in [press, slide(161.0), slide(196.0)] {
                cx.update_window(owner, |_, window, cx| window.dispatch_event(event, cx))
                    .unwrap();
                cx.run_until_parked();
            }
            assert!(cx.update(|cx| cx.has_active_drag()));
        },
        edit_long_queue,
    );
}
