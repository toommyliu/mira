use std::path::Path;

use gpui::{App, Entity, Size};

use super::{account_page::servers, *};
use crate::fleet::servers::ServerDirectory;
use crate::net::Server;

fn waiting(name: &str) -> ScriptState {
    ScriptState::test(script(name).to_str().unwrap(), ScriptPhase::Queued, None)
}

pub(super) fn shoot(
    name: &str,
    window_size: Size<gpui::Pixels>,
    scene: Scene,
    view: Option<&str>,
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static,
) {
    shoot_with(name, window_size, scene, view, |_, _| {}, act);
}

pub(super) fn hover_at(
    x: f32,
    y: f32,
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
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

pub(super) fn click_at(
    x: f32,
    y: f32,
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    click_button_at(x, y, gpui::MouseButton::Left)
}

fn click_button_at(
    x: f32,
    y: f32,
    button: gpui::MouseButton,
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, owner| {
        let position = gpui::point(px(x), px(y));
        cx.update_window(owner, |_, window, cx| {
            for event in [
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button,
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

pub(super) fn shoot_with(
    name: &str,
    window_size: Size<gpui::Pixels>,
    scene: Scene,
    view: Option<&str>,
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) + 'static,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let view = view.map(str::to_owned);
    for written in mira_ui::snapshot_with(
        name,
        window_size,
        |window, cx| manager_scene(&dir, scene, view.as_deref(), window, cx, &act),
        interact,
    ) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

pub(super) fn manager_scene(
    dir: &Path,
    scene: Scene,
    view: Option<&str>,
    window: &mut Window,
    cx: &mut App,
    act: impl Fn(&mut Manager, &mut Window, &mut Context<Manager>),
) -> Entity<Manager> {
    write_accounts(dir, &shown_scripts());
    crate::settings::init(dir.join("settings.json"), cx);
    crate::script_inputs::init(dir.join("inputs"), cx);
    crate::accounts::install_from(dir, cx);
    account_settings::init(dir.join("characters"), cx);
    init_schedules(dir, fixed_now, cx);
    let presences = scene_presences(scene, Instant::now(), &shown_scripts());
    cx.new(|cx| {
        supply(presences, cx);
        let mut manager = Manager::new(cx);
        manager.page = page_of(view, cx);
        act(&mut manager, window, cx);
        manager
    })
}

pub(super) fn opening() -> Size<gpui::Pixels> {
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
fn snapshot_the_overview_and_a_setup() {
    shoot(
        "manager-fresh",
        opening(),
        Scene::NotStarted,
        None,
        |_, _, cx| supply(HashMap::new(), cx),
    );
    shoot(
        "manager-overview",
        opening(),
        Scene::MidRun,
        None,
        |_, _, _| {},
    );
    for (name, size) in [
        ("manager-overview-needs-you", opening()),
        ("manager-overview-needs-you-min", size(px(720.0), px(420.0))),
    ] {
        shoot(name, size, Scene::MidRun, None, |manager, _, cx| {
            let confirm = DialogRequest::Confirm {
                message: "The next fight needs a Scroll of Enrage and this account has 5,000 gold left.\n\nBuy ten for 4,000 gold? The boss resets in twelve minutes, and everyone else in the room is ready and waiting for this account to come back.".into(),
                title: None,
                confirm: Some("Buy".into()),
                cancel: Some("Skip".into()),
            };
            let (presence, tab) = asking("alt1", confirm);
            set_presence(id("alt1"), presence, cx);
            TabRegistry::supply_tabs(vec![tab], cx);
            manager.set_filter(Some(Standing::NeedsYou), cx);
        });
    }
    shoot_with(
        "manager-overview-hover",
        opening(),
        Scene::MidRun,
        None,
        hover_at(330.0, 125.0),
        |_, _, _| {},
    );
    shoot_with(
        "manager-overview-status-focus",
        opening(),
        Scene::MidRun,
        None,
        |cx, owner| mira_ui::press_keys(cx, owner, &["tab"; 8]),
        |manager, window, cx| window.focus(&manager.focus, cx),
    );
    for (name, setup) in [
        ("manager-setup-menu", "Daily"),
        ("manager-setup-menu-current", "Warlord farm"),
    ] {
        shoot_with(
            name,
            opening(),
            Scene::MidRun,
            Some(setup),
            |cx, owner| {
                hover_at(188.0, 234.0)(cx, owner);
                click_at(188.0, 234.0)(cx, owner);
            },
            |_, _, _| {},
        );
    }
    shoot_with(
        "manager-setup-hover",
        opening(),
        Scene::MidRun,
        Some("Daily"),
        hover_at(80.0, 242.0),
        |_, _, cx| {
            let long = "A very long script name that runs past the sidebar.ts";
            set_script(id_of("Warlord farm", cx), Some(long.into()), cx);
            rename(
                id_of("Warlord farm", cx),
                "Warlord farm with a long name",
                cx,
            );
        },
    );
    shoot(
        "manager-overview-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        None,
        |_, _, _| {},
    );
    shoot(
        "manager-overview-no-sidebar",
        opening(),
        Scene::MidRun,
        None,
        |_, _, cx| {
            crate::settings::set_manager_sidebar(false, cx);
            let update =
                crate::updates::UpdateState::available_preview(semver::Version::new(0, 2, 0), None);
            cx.set_global(crate::updates::UpdateController::preview(update));
        },
    );
    shoot(
        "manager-setup-no-sidebar-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        Some("Daily"),
        |_, _, cx| crate::settings::set_manager_sidebar(false, cx),
    );
    for (name, scene) in [
        ("manager-not-started", Scene::NotStarted),
        ("manager-mid-run", Scene::MidRun),
        ("manager-done", Scene::Done),
    ] {
        shoot(name, opening(), scene, Some("Daily"), |_, _, _| {});
    }
    shoot(
        "manager-setup-empty",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |_, _, cx| {
            change_setup(id_of("Daily", cx), cx, |setup| {
                setup.members.clear();
                setup.queue.clear();
            });
        },
    );
    shoot(
        "manager-setup-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        Some("Daily"),
        |_, _, _| {},
    );
}

#[test]
fn snapshot_a_selection_at_opening_and_minimum_size() {
    let select = |manager: &mut Manager, _: &mut Window, _: &mut Context<Manager>| {
        manager.checked.extend(["main", "alt2", "alt8"].map(id));
    };
    shoot("manager-selected", opening(), Scene::MidRun, None, select);
    shoot(
        "manager-selected-server",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            let tabs = ["main", "alt1", "alt2"].map(|username| {
                let presence = online(username, "battleon", "Enter", None);
                set_presence(id(username), presence.clone(), cx);
                let mut tab = tab_for(username, &presence);
                let server = if username == "alt2" {
                    "Galanoth"
                } else {
                    "Artix"
                };
                tab.status.place.as_mut().unwrap().server = Some(server.into());
                tab
            });
            TabRegistry::supply_tabs(tabs.into(), cx);
            cx.set_global(ServerDirectory::sample(servers()));
            manager.checked.extend(["main", "alt1", "alt2"].map(id));
            manager.move_servers(["main", "alt1", "alt2"].map(id).into(), HashSet::new(), cx);
        },
    );
    shoot(
        "manager-selected-min",
        size(px(720.0), px(420.0)),
        Scene::MidRun,
        None,
        move |manager, window, cx| {
            let presence = online("alt8", "battleon", "Enter", None);
            let mut tab = tab_for("alt8", &presence);
            let mut script = (*tab.status.script).clone();
            script.can_retry = true;
            tab.status.script = Arc::new(script);
            tab.controls.login = true;
            TabRegistry::supply_tabs(vec![tab], cx);
            select(manager, window, cx)
        },
    );
}

#[test]
fn snapshot_manager_display_name() {
    shoot_with(
        "manager-account-name-focus",
        opening(),
        Scene::MidRun,
        None,
        |cx, owner| mira_ui::press_keys(cx, owner, &["escape"]),
        |manager, window, cx| {
            let account = id("alt8");
            AccountsStore::set_display_name(&account, "Daily quests", cx).unwrap();
            manager.open_page(account, cx);
            manager.rename_account(window, cx);
        },
    );
    for (name, scene, y, picking) in [
        (
            "manager-account-menu-offline",
            Scene::NotStarted,
            73.0,
            false,
        ),
        ("manager-account-menu", Scene::MidRun, 166.0, false),
        (
            "manager-account-menu-selection",
            Scene::NotStarted,
            73.0,
            true,
        ),
    ] {
        shoot_with(
            name,
            opening(),
            scene,
            None,
            click_button_at(300.0, y, gpui::MouseButton::Right),
            move |manager, _, _| {
                if picking {
                    manager.checked.extend(["main", "alt2"].map(id));
                }
            },
        );
    }
    for (name, window, custom_name, rename) in [
        ("manager-account-rename", opening(), None, true),
        (
            "manager-account-rename-min",
            size(px(720.0), px(420.0)),
            Some("Daily quests"),
            true,
        ),
        (
            "manager-account-rename-long-min",
            size(px(720.0), px(420.0)),
            Some("The account whose display name nobody ever thought to shorten"),
            true,
        ),
        (
            "manager-account-named",
            opening(),
            Some("Daily quests"),
            false,
        ),
    ] {
        shoot(
            name,
            window,
            Scene::MidRun,
            None,
            move |manager, window, cx| {
                let account = id("alt8");
                if let Some(name) = custom_name {
                    AccountsStore::set_display_name(&account, name, cx).unwrap();
                }
                manager.open_page(account, cx);
                if rename {
                    manager.rename_account(window, cx);
                }
            },
        );
    }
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
                &Default::default(),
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
            manager.close(targets, HashSet::new(), cx)
        },
    );
    for (name, username) in [
        ("manager-dialog-remove", "alt7"),
        ("manager-dialog-remove-in-setup", "alt4"),
    ] {
        shoot(
            name,
            opening(),
            Scene::NotStarted,
            None,
            move |manager, _, cx| {
                let account = accounts(cx, &[username]).remove(0);
                manager.open_page(account.id(), cx);
                manager.ask(Ask::Remove { account }, cx);
            },
        );
    }
    shoot(
        "manager-dialog-delete",
        opening(),
        Scene::NotStarted,
        Some("Daily"),
        |manager, _, cx| manager.ask_delete(id_of("Daily", cx), cx),
    );
    shoot(
        "manager-add-account",
        opening(),
        Scene::MidRun,
        None,
        |manager, _, cx| {
            cx.set_global(ServerDirectory::sample(servers()));
            manager.edit(None, cx);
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
                Server::sample("Twig", 1000, 1000, 57),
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
        click_at(555.0, 339.0),
        |manager, _, cx| {
            let alt2 = accounts(cx, &["alt2"]).remove(0);
            let mut members = Server::sample("Sir Ver", 1000, 1000, 240);
            members.members = true;
            let mut offline = Server::sample("Galanoth", 0, 1000, 0);
            offline.online = false;
            offline.ping = None;
            cx.set_global(ServerDirectory::sample_at(
                vec![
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
                ],
                crate::moment::Moment::ago(Duration::from_secs(10)),
            ));
            manager.edit(Some(&alt2), cx)
        },
    );
}

#[test]
fn snapshot_retrying_the_server_picker() {
    for (name, retry) in [
        ("manager-server-failed", false),
        ("manager-server-checking", true),
    ] {
        shoot_with(
            name,
            opening(),
            Scene::MidRun,
            None,
            move |cx, owner| {
                click_at(555.0, 339.0)(cx, owner);
                mira_ui::press_keys(cx, owner, &["up"]);
                if retry {
                    mira_ui::press_keys(cx, owner, &["enter"]);
                }
            },
            |manager, _, cx| {
                manager.edit(None, cx);
                cx.set_global(ServerDirectory::sample_after_failure(servers()));
            },
        );
    }
}

#[test]
fn snapshot_failed_server_checks() {
    fn fail(list: &[Server], cx: &mut gpui::HeadlessAppContext) {
        cx.update(|cx| {
            if list.is_empty() {
                cx.set_global(ServerDirectory::sample_after_failure(Vec::new()));
            } else {
                let checked = crate::moment::Moment::ago(Duration::from_secs(12 * 60));
                cx.set_global(ServerDirectory::sample_at(list.to_vec(), checked));
                ServerDirectory::fail(cx);
            }
        });
    }
    fn open_mover(manager: &mut Manager, _: &mut Window, cx: &mut Context<Manager>) {
        cx.set_global(ServerDirectory::sample(servers()));
        manager.checked.extend(["main", "alt2"].map(id));
        manager.move_servers(["main", "alt2"].map(id).into(), HashSet::new(), cx);
    }
    for (listed, list) in [("empty", Vec::new()), ("listed", servers())] {
        shoot_with(
            &format!("manager-servers-failed-menu-{listed}"),
            opening(),
            Scene::MidRun,
            None,
            |cx, owner| {
                fail(&list, cx);
                click_at(555.0, 339.0)(cx, owner);
            },
            |manager, _, cx| {
                cx.set_global(ServerDirectory::sample(servers()));
                manager.edit(None, cx);
            },
        );
        shoot_with(
            &format!("manager-servers-failed-mover-{listed}"),
            opening(),
            Scene::MidRun,
            None,
            |cx, _| fail(&list, cx),
            open_mover,
        );
        shoot_with(
            &format!("manager-servers-failed-page-{listed}"),
            opening(),
            Scene::MidRun,
            None,
            |cx, _| fail(&list, cx),
            |manager, _, cx| {
                cx.set_global(ServerDirectory::sample(servers()));
                let presence = signing_in(Login::ChooseServer);
                TabRegistry::supply_tabs(vec![tab_for("alt1", &presence)], cx);
                set_presence(id("alt1"), presence, cx);
                manager.open_page(id("alt1"), cx);
            },
        );
    }
    let many: Vec<Server> = (1..=12)
        .map(|n| Server::sample(&format!("Server {n}"), 100 * n, 2000, 50))
        .collect();
    shoot_with(
        "manager-servers-failed-mover-short",
        super::account_page::minimum(),
        Scene::MidRun,
        None,
        |cx, _| fail(&many, cx),
        open_mover,
    );
    shoot_with(
        "manager-servers-failed-mover-large-text",
        opening(),
        Scene::MidRun,
        None,
        |cx, _| {
            fail(&servers(), cx);
            cx.update(|cx| {
                cx.global_mut::<mira_ui::Theme>().typography =
                    mira_ui::theme::Typography::sized(16.0);
            })
        },
        open_mover,
    );
}

fn farming(script: Option<ScriptState>) -> Presence {
    let playing = online("main", "battleon", "Enter", script);
    Presence::Open(Summary {
        activity: Some("18/50 Bone Dust".into()),
        ..playing.live().unwrap().clone()
    })
}

#[test]
fn snapshot_every_card_state() {
    let now = Instant::now();
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let playing = |script| online("main", "battleon", "Enter", script);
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
        ("running", farming(daily(ScriptPhase::Running, minutes(14)))),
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
    shoot_states("manager-states", size(px(1000.0), px(1272.0)), &states);
}

fn shoot_states(name: &str, window_size: Size<gpui::Pixels>, states: &[(&str, Presence)]) {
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
        serde_json::json!({ "version": 2, "accounts": accounts, "setups": [] }).to_string(),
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
            manager.page = page_of(Some("Every state"), cx);
            manager
        })
    }) {
        assert!(written.exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_cards_with_scripts_queued() {
    use crate::windows::glance::tests::with_queue;
    let now = Instant::now();
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let ended = |name: &str, phase, at| Some(ended(name, phase, minutes(at)));
    let playing = |script| online("main", "battleon", "Enter", script);
    let signed_out = |login, script| Presence::Open(Summary::test(login, script));
    let long = "legion-revenant-fealty-and-exalted-crown-farm.ts";
    let farming = farming(ended("daily.ts", ScriptPhase::Running, 14));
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
    shoot_states("manager-queues-min", size(px(720.0), px(680.0)), &states);
    shoot_states("manager-queues", opening(), &states);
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
            crate::script_inputs::init(dir.join("inputs"), cx);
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
        ("disconnected one", "disconnectedone", signing_in(Login::Disconnected(Relogin::GaveUp("no server".into())))),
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
        serde_json::json!({ "version": 2, "accounts": accounts, "setups": [] }).to_string(),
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
    let cases: [Case; 6] = [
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
            "stress-manager-empty-setup",
            (720.0, 420.0),
            Some("No script"),
            |_, _, _| {},
        ),
    ];
    for (name, (w, h), view, act) in cases {
        let view = view.map(str::to_owned);
        for written in mira_ui::snapshot(name, size(px(w), px(h)), |window, cx| {
            crate::settings::init(dir.join("settings.json"), cx);
            crate::script_inputs::init(dir.join("inputs"), cx);
            crate::accounts::install_from(&dir, cx);
            init_schedules(&dir, fixed_now, cx);
            let presences = states
                .iter()
                .map(|(_, username, presence)| (id(username), presence.clone()))
                .collect();
            cx.new(|cx| {
                supply(presences, cx);
                let mut manager = Manager::new(cx);
                manager.page = page_of(view.as_deref(), cx);
                act(&mut manager, window, cx);
                manager
            })
        }) {
            assert!(written.exists());
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_manager_account_mode() {
    for (name, username, lite) in [
        ("manager-account-mode-standard", Some("alt8"), false),
        ("manager-account-mode-lite", Some("alt8"), true),
        ("manager-account-mode-closed", Some("alt4"), false),
        ("manager-account-mode-add", None, false),
    ] {
        shoot_with(
            name,
            opening(),
            Scene::MidRun,
            None,
            |cx, owner| {
                if lite {
                    click_at(615.0, 335.0)(cx, owner);
                }
            },
            move |manager, _, cx| {
                crate::settings::enable_lite_tabs(cx);
                cx.set_global(ServerDirectory::sample(vec![Server::sample(
                    "Twig", 451, 1000, 57,
                )]));
                let account = username.map(|name| accounts(cx, &[name]).remove(0));
                manager.edit(account.as_ref(), cx);
            },
        );
    }
}
