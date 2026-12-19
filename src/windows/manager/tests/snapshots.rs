use gpui::Size;

use super::*;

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
            init_schedules(&dir, fixed_now, cx);
            let now = Instant::now();
            let (fake, started) = fake(scene, now, &shown_scripts());
            cx.new(|cx| {
                let mut manager = Manager::new(path.clone(), HeaderValue::from_static("test"), cx);
                cx.set_global(fake);
                manager.recent = vec![script("daily.ts"), script("warlord.ts"), script("hunt.ts")];
                if let Some(started) = started {
                    start_run(&manager, "Daily", started, cx);
                }
                if let Some(view) = &view {
                    manager.view = View::Setup(manager.id_of(view));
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
            manager.dotnet = Notice::watch(window, cx, |manager| &mut manager.dotnet);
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
        |manager, _, cx| {
            manager.set_launch(manager.id_of("Daily"), |launch| launch.grid = true, cx)
        },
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
        hover_at(262.0, 122.0),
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
            manager.set_setup_script(manager.id_of("Daily"), Some(path), cx);
            manager.set_setup_script(manager.id_of("Warlord farm"), None, cx);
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
            let daily = manager.id_of("Daily");
            manager.set_setup_script(daily, None, cx);
            manager.edit_setup(daily, window, cx);
        },
    );
    shoot(
        "manager-edit",
        opening(),
        Scene::MidRun,
        None,
        |manager, window, cx| {
            manager.view = View::Setup(manager.id_of("Daily"));
            manager.cursor = Some(id("main"));
            manager.checked.insert(id("main"));
            manager.edit_setup(manager.id_of("Daily"), window, cx)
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
            let targets = accounts(manager, &["alt2", "main"]);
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
            cx.global_mut::<Fake>().presences.insert(
                id("main"),
                online(
                    "main",
                    "yulgar",
                    "Enter",
                    Some(ended("hunt.ts", ScriptPhase::Running, Instant::now())),
                ),
            );
            let daily = manager.setup().unwrap();
            let accounts = manager.accounts.as_ref().ok().unwrap();
            let start = StartMode::Continue;
            let Err(Unstarted::Conflicts(conflicts)) =
                super::prepare_saved_setup(daily, accounts, start, Conflicts::Ask, cx)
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
            let targets = accounts(manager, &["alt2", "alt1", "alt8"]);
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
                    setup: manager.id_of("Daily"),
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
            let alt2 = accounts(manager, &["alt2"]).remove(0);
            manager.servers.list = vec![
                crate::net::Server::sample("Twilly", 846, 1000, 59),
                crate::net::Server::sample("Twig", 451, 1000, 57),
                crate::net::Server::sample("Swordhaven (EU)", 172, 1000, 161),
            ];
            manager.servers.check = super::Check::Done(Instant::now());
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
            let alt2 = accounts(manager, &["alt2"]).remove(0);
            let mut members = crate::net::Server::sample("Sir Ver", 1000, 1000, 240);
            members.members = true;
            let mut offline = crate::net::Server::sample("Galanoth", 0, 1000, 0);
            offline.online = false;
            offline.ping = None;
            manager.servers.list = vec![
                crate::net::Server::sample("Twilly", 846, 1000, 59),
                crate::net::Server::sample("Twig", 451, 1000, 57),
                crate::net::Server::sample("Swordhaven (EU)", 172, 1000, 161),
                members,
                offline,
                crate::net::Server::sample("Artix", 990, 1000, 61),
                crate::net::Server::sample("Alteon", 8, 1000, 63),
                crate::net::Server::sample("Espada", 54, 1000, 60),
                crate::net::Server::sample("Gravelyn", 120, 1000, 64),
                crate::net::Server::sample("Safiria", 77, 1000, 58),
                crate::net::Server::sample("Sepulchure", 301, 1000, 62),
                crate::net::Server::sample("Yorumi", 412, 1000, 1204),
            ];
            manager.servers.check = super::Check::Done(Instant::now());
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
        init_schedules(&dir, fixed_now, cx);
        let presences = states
            .iter()
            .map(|(name, presence)| (id(name), presence.clone()))
            .collect();
        cx.new(|cx| {
            let mut manager = Manager::new(path.clone(), HeaderValue::from_static("test"), cx);
            cx.set_global(Fake {
                presences,
                finished: HashMap::from([
                    ((id("done"), script("daily.ts")), minutes(5)),
                    ((id("finished-before-run"), script("daily.ts")), minutes(90)),
                ]),
            });
            start_run(&manager, "Every state", minutes(30), cx);
            manager.view = View::Setup(manager.id_of("Every state"));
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
            init_schedules(&dir, fixed_now, cx);
            cx.new(|cx| Manager::new(path.clone(), HeaderValue::from_static("test"), cx))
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
    let cases: [(&str, (f32, f32), Option<&str>, Act); 8] = [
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
                    manager.id_of("Daily quests, weekly bosses and the seasonal event farm"),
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
            init_schedules(&dir, fixed_now, cx);
            let presences = states
                .iter()
                .map(|(_, username, presence)| (id(username), presence.clone()))
                .collect();
            cx.new(|cx| {
                let mut manager = Manager::new(path.clone(), HeaderValue::from_static("test"), cx);
                cx.set_global(Fake {
                    presences,
                    finished: HashMap::new(),
                });
                start_run(&manager, long_setup, minutes(60 * 30), cx);
                if let Some(view) = &view {
                    manager.view = View::Setup(manager.id_of(view));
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
            let Ok(accounts) = &mut manager.accounts else {
                panic!("the accounts didn't load");
            };
            let farm = match accounts.setup_named(LONG_SETUP) {
                Some(renamed) => renamed.id(),
                None => {
                    let farm = accounts.setup_named("Warlord farm").unwrap().id();
                    accounts.rename_setup(farm, LONG_SETUP).unwrap();
                    farm
                }
            };
            manager.view = View::Setup(farm);
            act(manager, window, cx);
        },
    );
}

fn edit_long_schedule(
    edit: impl Fn(&mut super::ScheduleForm, &mut gpui::App) + 'static,
) -> impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static {
    move |manager, _, cx| {
        manager.edit_schedule(manager.id_of(LONG_SETUP), cx);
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
            manager.edit_schedule(manager.id_of(LONG_SETUP), cx);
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
            let farm = manager.id_of(LONG_SETUP);
            manager.set_setup_script(farm, None, cx);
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
            manager.edit_schedule(manager.id_of(LONG_SETUP), cx);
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
        "manager-schedule-start-menu",
        click_at(705.0, 62.0),
        |_, _, _| {},
    );
    shoot_scheduled(
        "manager-schedule-hover-card",
        hover_at(100.0, 165.0),
        |manager, _, cx| {
            manager.set_setup_script(manager.id_of(LONG_SETUP), Some(script("Warlord.cs")), cx)
        },
    );
    shoot_scheduled(
        "manager-schedule-dotnet",
        |_, _| {},
        |manager, _, cx| {
            manager.set_setup_script(manager.id_of(LONG_SETUP), Some(script("Warlord.cs")), cx);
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

#[test]
fn snapshot_setup_assignments_min() {
    fn edit_assignments(manager: &mut Manager, window: &mut Window, cx: &mut Context<Manager>) {
        let id = manager.id_of("Daily");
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
            setup.preset = preset;
            setup.members[1].assignment = Some(Assignment {
                script: script("hunt.ts"),
                preset: None,
            });
        });
        manager.edit_setup(id, window, cx);
    }

    shoot(
        "manager-assignments-min",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        edit_assignments,
    );
    shoot_with(
        "manager-preset-menu-min",
        size(px(720.0), px(420.0)),
        Scene::NotStarted,
        Some("Daily"),
        click_at(310.0, 133.0),
        edit_assignments,
    );
    shoot(
        "manager-dialog-change-script",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, window, cx| {
            edit_assignments(manager, window, cx);
            manager.change_script(
                manager.id_of("Daily"),
                Some(id("main")),
                Some(script("hunt.ts")),
                cx,
            );
            assert!(manager.confirm.as_ref().is_some_and(|c| c.open));
        },
    );
}
