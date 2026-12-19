use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use futures::FutureExt as _;
use gpui::{AppContext as _, Context, Focusable as _, Size, Window, px, size};
use mira_ui::{Tone, primitives::text_field::Find};
use reqwest::header::HeaderValue;

use super::{
    Ask, Fake, Manager, View, games,
    schedule::{Kind, Part},
};
use crate::{
    accounts::{
        Account, AccountId, Accounts, account_settings,
        setups::{Assignment, Member, Setup, SetupId},
    },
    data_file::block_replacement,
    tabs::{
        jobs::{JobRequest, ScriptPhase},
        launches::Attention,
        presence::{Character, Home, Login, Place, Presence, ScriptState, Summary, Waits},
        registry::{TabRegistry, TabWindow},
        script::ScriptHost,
        script_catalog::ScriptCatalog,
        setup::{
            Conflicts, DispatchFuture, DispatchOutcome, SetupCoordinator, StartMode, Unstarted,
            home_of, join_saved_setup, setup_activity, setup_done, setup_started,
        },
    },
    windows::{Client, client},
};

const ROSTER: [(&str, &str, u32, &str); 10] = [
    ("main", "Twig", 100, "ArchPaladin"),
    ("alt1", "Twig", 100, "Legion Revenant"),
    ("alt2", "Twig", 100, "Void Highlord"),
    ("alt3", "Twig", 97, "Verus DoomKnight"),
    ("alt4", "Twig", 100, "Lord Of Order"),
    ("alt5", "Twig", 88, "Chaos Avenger"),
    ("alt6", "Twig", 100, "Dragon of Time"),
    (
        "account with a long name",
        "Twig",
        64,
        "Chrono ShadowHunter",
    ),
    ("alt7", "", 100, "Blaze Binder"),
    ("alt8", "Twig", 12, "Rogue"),
];
const DAILY: [&str; 8] = [
    "main",
    "alt2",
    "alt5",
    "alt6",
    "alt1",
    "alt4",
    "alt3",
    "accountwithalongname",
];

fn shown_scripts() -> PathBuf {
    std::env::temp_dir().join("aqw/scripts")
}

fn script(name: &str) -> PathBuf {
    shown_scripts().join(name)
}

fn start_run(manager: &Manager, setup: &str, at: Instant, cx: &mut gpui::App) {
    let id = manager.id_of(setup);
    let script = manager.setup_by(id).unwrap().script.clone().unwrap();
    use crate::tabs::{queue::EntryId, requests::MemberProgress};
    let fake = cx.global::<Fake>();
    let states: Vec<_> = manager
        .setup_by(id)
        .unwrap()
        .members
        .iter()
        .filter_map(|member| {
            let account = member.id();
            let progress = if let Some(time) = fake
                .finished
                .get(&(account.clone(), script.clone()))
                .filter(|time| **time >= at)
            {
                MemberProgress::Finished(*time)
            } else {
                let presence = fake.presences.get(&account)?;
                if presence.running() == Some(&script) {
                    MemberProgress::Running(EntryId::next())
                } else if presence.queued() == Some(&script) {
                    MemberProgress::Waiting(EntryId::next())
                } else {
                    return None;
                }
            };
            Some((account, progress))
        })
        .collect();
    let (run, _) = cx
        .global_mut::<SetupCoordinator>()
        .begin(id, &script, true, at);
    for (account, progress) in states {
        run.fixture(account, progress);
    }
}

fn id(username: &str) -> AccountId {
    AccountId::of(username)
}

fn ended(name: &str, phase: ScriptPhase, at: Instant) -> ScriptState {
    ScriptState::test(script(name).to_str().unwrap(), phase, Some(at))
}

fn waiting(name: &str) -> ScriptState {
    ScriptState::test(script(name).to_str().unwrap(), ScriptPhase::Queued, None)
}

fn online(username: &str, area: &str, cell: &str, script: Option<ScriptState>) -> Presence {
    let (_, server, level, class) = ROSTER
        .iter()
        .find(|(name, ..)| name.replace(' ', "") == username)
        .copied()
        .unwrap();
    Presence::Open(Summary {
        place: Some(Place {
            server: Some(server.into()),
            area: Some(area.to_owned().into()),
            cell: Some(cell.to_owned().into()),
        }),
        character: Some(Character {
            level: Some(level),
            class: Some(class.into()),
        }),
        ..Summary::test(Login::Online, script)
    })
}

fn signing_in(login: Login) -> Presence {
    Presence::Open(Summary::test(login, None))
}

#[derive(Clone, Copy)]
enum Scene {
    NotStarted,
    MidRun,
    Done,
}

fn fake(scene: Scene, now: Instant, scripts: &std::path::Path) -> (Fake, Option<Instant>) {
    let minutes = |count: u64| now - Duration::from_secs(count * 60);
    let state =
        |name: &str, phase, at| ScriptState::test(scripts.join(name).to_str().unwrap(), phase, at);
    let ended = |name: &str, phase, at| state(name, phase, Some(at));
    let waiting = |name: &str| state(name, ScriptPhase::Queued, None);
    let mut presences = HashMap::new();
    let mut finished = HashMap::new();
    let started = match scene {
        Scene::NotStarted => {
            for username in DAILY {
                presences.insert(
                    id(username),
                    Presence::Closed(Some(ended(
                        "daily.ts",
                        ScriptPhase::Finished,
                        minutes(20 * 60),
                    ))),
                );
            }
            None
        }
        Scene::MidRun => {
            let running =
                |minutes_ago| ended("daily.ts", ScriptPhase::Running, minutes(minutes_ago));
            presences.extend([
                (
                    id("main"),
                    online("main", "yulgar", "Enter", Some(running(14))),
                ),
                (
                    id("alt2"),
                    online("alt2", "darkoviaforest", "r1", Some(running(9))),
                ),
                (
                    id("alt6"),
                    online(
                        "alt6",
                        "battleon",
                        "Enter",
                        Some(ended(
                            "daily.ts",
                            ScriptPhase::Failed("Bank is full".into()),
                            minutes(1),
                        )),
                    ),
                ),
                (
                    id("alt1"),
                    online(
                        "alt1",
                        "tercessuinotlim",
                        "m2",
                        Some(ended("daily.ts", ScriptPhase::NeedsInput, minutes(11))),
                    ),
                ),
                (id("alt8"), online("alt8", "battleon", "Enter", None)),
                (
                    id("alt5"),
                    signing_in(Login::Failed("login didn't reach server selection".into())),
                ),
                (id("alt3"), signing_in(Login::Loading(Some(46)))),
                (
                    id("accountwithalongname"),
                    Presence::Waiting(Waits::ToOpen(Some(waiting("daily.ts")))),
                ),
                (
                    id("alt4"),
                    Presence::Closed(Some(ended("daily.ts", ScriptPhase::Finished, minutes(20)))),
                ),
            ]);
            finished.insert((id("alt4"), scripts.join("daily.ts")), minutes(20));
            Some(minutes(32))
        }
        Scene::Done => {
            for (index, username) in DAILY.into_iter().enumerate() {
                let at = minutes(3 + index as u64 * 5);
                finished.insert((id(username), scripts.join("daily.ts")), at);
                let state = ended("daily.ts", ScriptPhase::Finished, at);
                presences.insert(
                    id(username),
                    if index % 2 == 0 {
                        online(username, "battleon", "Enter", Some(state))
                    } else {
                        Presence::Closed(Some(state))
                    },
                );
            }
            Some(minutes(50))
        }
    };
    (
        Fake {
            presences,
            finished,
        },
        started,
    )
}

const NOW: &str = "2026-12-10T12:00:00Z";

fn init_schedules(
    dir: &std::path::Path,
    now: impl Fn() -> chrono::DateTime<chrono::Utc> + 'static,
    cx: &mut gpui::App,
) {
    crate::schedules::init(
        dir.join("schedules.json"),
        dir.join("scheduled-accounts.json"),
        now,
        cx,
    );
}

fn fixed_now() -> chrono::DateTime<chrono::Utc> {
    NOW.parse().unwrap()
}

impl Manager {
    fn id_of(&self, name: &str) -> SetupId {
        self.accounts
            .as_ref()
            .ok()
            .and_then(|accounts| accounts.setup_named(name))
            .unwrap_or_else(|| panic!("no setup is called {name}"))
            .id()
    }
}

fn write_scripts(dir: &std::path::Path) {
    for name in ["daily.ts", "warlord.ts", "hunt.ts"] {
        std::fs::write(dir.join(name), "export default function* () {}").unwrap();
    }
}

fn write_accounts(dir: &std::path::Path, scripts: &std::path::Path) -> PathBuf {
    let accounts: Vec<_> = ROSTER
        .iter()
        .map(|(name, server, ..)| {
            let mut account = serde_json::json!({
                "name": name,
                "username": name.replace(' ', ""),
                "password": "saved",
            });
            if !server.is_empty() {
                account["server"] = (*server).into();
            }
            account
        })
        .collect();
    let members: Vec<_> = DAILY
        .iter()
        .map(|username| serde_json::json!({ "username": username }))
        .collect();
    let path = dir.join("accounts.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "accounts": accounts,
            "setups": [
                { "name": "Daily", "script": scripts.join("daily.ts"), "members": members },
                {
                    "name": "Warlord farm",
                    "script": scripts.join("warlord.ts"),
                    "members": [{ "username": "main" }, { "username": "alt2" }],
                    "launch": { "newWindow": true, "grid": true },
                },
            ],
        }))
        .unwrap(),
    )
    .unwrap();
    path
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

fn accounts(manager: &Manager, usernames: &[&str]) -> Vec<Account> {
    manager.named(
        &usernames
            .iter()
            .map(|username| id(username))
            .collect::<Vec<_>>(),
    )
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

fn open_manager<'a>(
    name: &str,
    view: Option<&str>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_scripts(&dir);
    let path = write_accounts(&dir, &dir);
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        let executor = cx.background_executor().clone();
        let since = executor.now();
        init_schedules(&dir, move || fixed_now() + (executor.now() - since), cx);
        Client::bind(cx);
    });
    let (manager, cx) = cx.add_window_view(|_, cx| {
        let mut manager = Manager::new(path, HeaderValue::from_static("test"), cx);
        cx.set_global(fake(Scene::MidRun, Instant::now(), &dir).0);
        manager.view = view.map_or(View::All, |name| View::Setup(manager.id_of(name)));
        manager
    });
    (manager, cx, dir)
}

#[gpui::test]
fn setup_rows_switch_on_click_and_script_lines_preview_their_paths(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-row-hover", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let mods = gpui::Modifiers::none();
    let account_script = gpui::point(px(262.0), px(122.0));
    cx.simulate_mouse_move(account_script, None, mods);
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-line-main-card").is_none());
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-line-main-card").is_some());
    cx.simulate_mouse_move(gpui::point(px(8.0), px(300.0)), None, mods);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    let daily_path = gpui::point(px(100.0), px(136.0));
    cx.simulate_mouse_move(daily_path, None, mods);
    cx.simulate_click(daily_path, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| m.view == View::Setup(m.id_of("Daily"))));

    let warlord_padding = gpui::point(px(175.0), px(180.0));
    cx.simulate_mouse_move(warlord_padding, None, mods);
    cx.simulate_click(warlord_padding, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| m.view == View::Setup(m.id_of("Warlord farm"))));

    let daily_actions = gpui::point(px(184.0), px(115.0));
    cx.simulate_mouse_move(daily_actions, None, mods);
    cx.simulate_click(daily_actions, mods);
    cx.run_until_parked();
    let edit = gpui::point(px(225.0), px(148.0));
    cx.simulate_mouse_move(edit, None, mods);
    cx.simulate_click(edit, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| {
        m.editing
            .as_ref()
            .is_some_and(|editing| editing.setup == m.id_of("Daily"))
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reopening_mira_opens_the_configured_window_only_when_all_windows_are_closed() {
    let mut cx = gpui::TestAppContext::single();
    let dir = std::env::temp_dir().join(format!("mira-reopen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    std::fs::write(&settings, r#"{"start":"manager"}"#).unwrap();
    let client = cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(settings, cx);
        init_schedules(&dir, fixed_now, cx);
        client::init(
            dir.clone(),
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
        Client::open(Home::Shared, false, Attention::Front, cx)
    });
    let client = cx.foreground_executor().block_test(client).unwrap();
    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    assert_eq!(cx.windows(), [client.into()]);
    cx.update(|cx| {
        crate::windows::packets::open(
            client.entity(cx).unwrap(),
            crate::windows::ToolTarget::Selected,
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    client
        .update(&mut cx, |_, window, _| window.remove_window())
        .unwrap();
    assert!(cx.windows().is_empty());

    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    let [manager] = cx.windows().try_into().unwrap();
    assert!(manager.downcast::<Manager>().is_some());
    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    assert_eq!(cx.windows(), [manager]);
    cx.quit();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_a_script_names_it_by_its_meta(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("meta-name", None, cx);
    cx.update(|_, cx| cx.set_global(ScriptCatalog::default()));
    let hunt = dir.join("hunt.ts");
    std::fs::write(&hunt, "export const meta = { name: \"Hunt\" };").unwrap();
    cx.update(|_, cx| {
        let mut running = ScriptState::queued(&hunt, cx);
        running.shown.phase = ScriptPhase::Running;
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), online("main", "yulgar", "Enter", Some(running)));
    });
    cx.run_until_parked();
    let title = manager.update(cx, |manager, cx| {
        let targets = accounts(manager, &["main"]);
        manager.stop(targets, cx);
        match &manager.confirm.as_ref().unwrap().ask {
            Ask::Stop { title, .. } => title.clone(),
            _ => panic!("stopping asks first"),
        }
    });
    assert_eq!(title, "Stop Hunt on main?");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_a_running_account_asks_only_while_the_setting_is_on(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-running", None, cx);
    let asks = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.confirm = None;
            let targets = accounts(manager, &["alt2"]);
            manager.close(targets, cx);
            manager
                .confirm
                .as_ref()
                .is_some_and(|confirm| matches!(confirm.ask, Ask::Close { .. }))
        })
    };
    assert!(asks(cx));
    cx.update(|_, cx| crate::settings::set_confirm_close(false, cx));
    assert!(!asks(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn start_with_remembers_the_script_only_once_the_start_goes_ahead(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-with", None, cx);
    let remembered = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            manager
                .setup_by(manager.id_of("Daily"))
                .and_then(|setup| setup.script.clone())
        })
    };
    let start_with_hunt = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.start_with(manager.id_of("Daily"), dir.join("hunt.ts"), cx);
        });
        cx.run_until_parked();
    };
    let path = dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap().id();
    saved
        .edit_setup(farm, |setup| setup.launch.grid = false)
        .unwrap();
    let before = crate::accounts::READS.get();
    start_with_hunt(cx);
    manager.update(cx, |manager, cx| manager.dismiss(cx));
    assert_eq!(remembered(cx), Some(dir.join("daily.ts")));
    start_with_hunt(cx);
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(false, window, cx)));
    cx.run_until_parked();
    assert_eq!(remembered(cx), Some(dir.join("hunt.ts")));
    assert_eq!(crate::accounts::READS.get() - before, 1);
    let reopened = Accounts::open(path).unwrap();
    assert!(!reopened.setup(farm).unwrap().launch.grid);
    assert_eq!(
        reopened.setup_named("Daily").unwrap().script,
        Some(dir.join("hunt.ts"))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn arrow_keys_in_a_setup_being_edited_scroll_the_cursor_into_view(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-keys", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.edit_setup(manager.id_of("Daily"), window, cx);
            window.focus(&manager.focus, cx);
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down down down down");
    cx.run_until_parked();
    let cursor_in_view = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let setup = manager.setup_by(manager.id_of("Daily")).unwrap();
            let index = manager
                .members(setup)
                .iter()
                .position(|account| manager.cursor.as_ref() == Some(&account.id()))
                .unwrap();
            let scroll = &manager.grid_scroll;
            let (view, shift) = (scroll.bounds(), scroll.offset().y);
            scroll.bounds_for_item(index).is_some_and(|card| {
                card.top() + shift >= view.top() && card.bottom() + shift <= view.bottom()
            })
        })
    };
    let scrolled = manager.read_with(cx, |manager, _| manager.grid_scroll.offset().y);
    assert!(scrolled < px(0.0));
    assert!(cursor_in_view(cx));
    manager.update(cx, |manager, _| manager.cursor = None);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert!(cursor_in_view(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_edit_menu_select_all_checks_every_shown_account(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("select-all", None, cx);
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    let select_all = mira_ui::primitives::text_field::SelectAll;
    assert!(cx.update(|window, cx| window.is_action_available(&select_all, cx)));
    cx.dispatch_action(select_all);
    manager.read_with(cx, |manager, cx| {
        assert!(!manager.checked.is_empty());
        assert_eq!(manager.checked.len(), manager.shown(cx).len());
    });
    cx.simulate_click(gpui::point(px(250.0), px(62.0)), gpui::Modifiers::none());
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(
            !manager.checked.is_empty(),
            "picking the filter that's already showing keeps the selection"
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_toolbar_keeps_its_filters_and_commands_inside_the_pane_at_every_width(
    cx: &mut gpui::TestAppContext,
) {
    for (name, view) in [("toolbar-all", None), ("toolbar-setup", Some("Daily"))] {
        let (_manager, cx, dir) = open_manager(name, view, cx);
        for width in 720..=1100 {
            cx.simulate_resize(size(px(width as f32), px(600.0)));
            cx.run_until_parked();
            let filters = cx.debug_bounds("toolbar-filters").unwrap();
            let end = cx.debug_bounds("toolbar-end").unwrap();
            assert!(
                filters.right() + px(8.0) <= end.left(),
                "{name} at {width}: the filters end at {:?} and the commands start at {:?}",
                filters.right(),
                end.left()
            );
            assert!(
                end.right() <= px(width as f32 - 12.0),
                "{name} at {width}: the commands end at {:?}",
                end.right()
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_finished_setup_with_a_long_script_name_still_says_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-again", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        let (mut fake, started) = fake(Scene::Done, Instant::now(), &dir);
        let long = script("daily-quests-weekly-bosses-and-the-seasonal-event-farm.ts");
        let with_long = |((account, _), at)| ((account, long.clone()), at);
        fake.finished = fake.finished.into_iter().map(with_long).collect();
        cx.set_global(fake);
        manager.set_setup_script(manager.id_of("Daily"), Some(long), cx);
        start_run(manager, "Daily", started.unwrap(), cx);
        cx.notify();
    });
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.run_until_parked();
    let end = cx.debug_bounds("toolbar-end").unwrap();
    let again = cx.debug_bounds("start-again").unwrap();
    assert!(
        again.size.width > px(0.0) && again.right() < end.right(),
        "the truncated label keeps again inside the button: {again:?} in {end:?}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn unfake(cx: &mut gpui::App) {
    if cx.has_global::<Fake>() {
        cx.remove_global::<Fake>();
    }
}

fn init_client(dir: &std::path::Path, cx: &mut gpui::VisualTestContext) {
    cx.update(|_, cx| {
        client::init(
            dir.to_path_buf(),
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        )
    });
}

#[gpui::test]
fn running_a_script_logs_in_a_signed_out_tab_that_waits_to_restart_it(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("run-held", None, cx);
    init_client(&dir, cx);
    let damaged = dir.join("broken-inputs.json");
    std::fs::write(&damaged, "{ not json").unwrap();
    manager.update(cx, |manager, cx| {
        crate::script_inputs::init(damaged, cx);
        let hunt = script("hunt.ts");
        let held = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Held, None);
        let dropped = Presence::Open(Summary::test(Login::Disconnected, Some(held)));
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), dropped);
        manager.run(accounts(manager, &["main"]), hunt, cx);
        assert!(manager.confirm.is_none());
    });
    cx.run_until_parked();
    let clients = cx.update(|_, cx| Client::clients(cx));
    let [client] = clients.as_slice() else {
        panic!("{} windows opened to log the account in", clients.len());
    };
    let main = id("main");
    let asked = client.read_with(cx, |client, cx| {
        client.holds(&main, cx) || TabRegistry::unopened(&main, cx).is_some()
    });
    assert!(asked, "the window was not asked to open the account");
    std::fs::remove_dir_all(dir).unwrap();
}

fn listed_in(
    client: &gpui::Entity<crate::windows::Client>,
    cx: &mut gpui::VisualTestContext,
) -> Vec<(PathBuf, Option<crate::script_inputs::Values>)> {
    client.read_with(cx, |client, cx| {
        let [tab] = client.views().try_into().expect("one tab opened");
        let entries = tab.read(cx).script.entries();
        entries
            .into_iter()
            .map(|entry| (entry.script, entry.values))
            .collect()
    })
}

fn kills(count: u32) -> crate::script_inputs::Values {
    let mut values = crate::script_inputs::Values::new();
    values.insert("kills".into(), count.into());
    values
}

#[test]
fn a_run_and_a_setup_start_keep_the_inputs_saved_when_they_were_asked_for() {
    for start_setup in [false, true] {
        let mut app = gpui::TestAppContext::single();
        let (manager, cx, dir) = open_manager("asked-inputs", None, &mut app);
        init_client(&dir, cx);
        let hunt = dir.join("warlord.ts");
        cx.update(|_, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            crate::script_inputs::save(&hunt, kills(1), cx);
        });
        let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
        manager.update(cx, |manager, cx| {
            unfake(cx);
            if start_setup {
                manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
            } else {
                manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
            }
        });
        while start_setup && cx.update(|_, cx| setup_started(farm, cx).is_none()) {
            assert!(cx.executor().tick());
        }
        cx.update(|_, cx| crate::script_inputs::save(&hunt, kills(2), cx));
        cx.run_until_parked();

        let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
        assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(1)))]);
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_manual_run_checks_live_work_after_reading_and_again_at_confirmation(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-conflicts", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    let running = |script: &str, cx: &mut gpui::App| {
        let state = ScriptState::test(
            dir.join(script).to_str().unwrap(),
            ScriptPhase::Running,
            None,
        );
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), online("main", "battleon", "Enter", Some(state)));
    };
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        cx.global_mut::<Fake>().presences.clear();
        crate::script_inputs::save(&hunt, kills(500), cx);
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
        running("daily.ts", cx);
    });
    cx.run_until_parked();
    let check_prompt = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            assert!(Client::clients(cx).is_empty());
            assert!(
                manager
                    .confirm
                    .as_ref()
                    .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
            );
        });
    };
    check_prompt(cx);
    cx.update(|window, cx| {
        crate::script_inputs::save(&hunt, kills(750), cx);
        running("warlord.ts", cx);
        manager.update(cx, |m, cx| m.confirm(true, window, cx));
    });
    cx.run_until_parked();
    check_prompt(cx);
    cx.update(|window, cx| manager.update(cx, |m, cx| m.confirm(true, window, cx)));
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(500)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_matches_effective_inputs_and_asks_before_replacing_different_values(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-values", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    std::fs::write(
        &hunt,
        r#"export const inputs = { kills: {type: "number", label: "Kills", default: 500} };"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| {
        let state = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Running, None);
        let mut summary = Summary::test(Login::Online, Some(state));
        std::sync::Arc::make_mut(&mut summary.script).effective_inputs = Some(kills(500).into());
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), Presence::Open(summary));
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        assert!(manager.confirm.is_none());
        crate::script_inputs::save(&hunt, kills(750), cx);
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        assert!(Client::clients(cx).is_empty());
        assert!(
            manager
                .confirm
                .as_ref()
                .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_still_checking_inputs_is_cancelled_when_the_manager_closes(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-closed", None, cx);
    init_client(&dir, cx);
    cx.update(|window, cx| {
        unfake(cx);
        manager.update(cx, |m, cx| {
            m.run(accounts(m, &["main"]), dir.join("hunt.ts"), cx)
        });
        window.remove_window();
    });
    drop(manager);
    cx.cx.run_until_parked();
    assert!(cx.cx.read(|cx| Client::clients(cx).is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_during_input_checks_cancels_only_its_manual_run(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-close-account", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(manager, &["main"]), cx);
    });
    cx.run_until_parked();

    let hunt = dir.join("hunt.ts");
    manager.update(cx, |manager, cx| {
        assert!(manager.presences(cx)[&id("main")].live().is_some());
        manager.run(accounts(manager, &["main", "alt2"]), hunt.clone(), cx);
        manager.close(accounts(manager, &["main"]), cx);
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::holding(&id("main"), cx).is_none()));
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, hunt);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_later_manual_run_supersedes_an_unfinished_check_for_the_same_account(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-order", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for script in ["daily.ts", "hunt.ts"] {
            manager.run(accounts(manager, &["main"]), dir.join(script), cx);
        }
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(
        listed_in(&client, cx),
        [(dir.join("hunt.ts"), Some(Default::default()))]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_on_an_idle_tab_goes_before_a_paused_job_missing_inputs(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-paused", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(manager, &["main"]), cx);
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let [tab] = client
        .read_with(cx, |client, _| client.views())
        .try_into()
        .unwrap();
    let daily = dir.join("daily.ts");
    let hunt = dir.join("hunt.ts");
    tab.update(cx, |tab, cx| {
        tab.edit_queue(cx, |queue| {
            let job = queue.add(daily.clone(), Default::default());
            queue.set_values(job, None);
        });
    });
    manager.update(cx, |m, cx| m.run(accounts(m, &["main"]), hunt.clone(), cx));
    cx.run_until_parked();
    assert_eq!(
        listed_in(&client, cx),
        [(hunt, Some(Default::default())), (daily, None)]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_account_queue_freezes_untouched_defaults_before_a_setup_joins(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("account-defaults", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    let hunt = dir.join("warlord.ts");
    std::fs::write(
        &hunt,
        r#"export const inputs = { kills: {type: "number", label: "Kills", default: 5} };"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        let setup = manager.id_of("Warlord farm");
        manager.change_setup(setup, cx, |s| s.members.truncate(1));
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt.clone(), Some(kills(5)))]);
    manager.update(cx, |manager, cx| manager.start_current(cx));
    cx.run_until_parked();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(5)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_a_conflict_keeps_the_completion_of_the_original_assignment(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("leave-finished", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        let mut original = manager.setup().unwrap().clone();
        original.members.retain(|member| member.id() == id("alt4"));
        let saved = manager.accounts.as_ref().ok().unwrap();
        cx.global_mut::<Fake>().presences.insert(
            id("alt4"),
            online(
                "alt4",
                "yulgar",
                "Enter",
                Some(ended("other.ts", ScriptPhase::Running, Instant::now())),
            ),
        );
        for change_default in [false, true] {
            start_run(
                manager,
                "Daily",
                Instant::now() - Duration::from_secs(3600),
                cx,
            );
            assert!(setup_done(&original, cx).contains(&id("alt4")));
            let mut changed = original.clone();
            if change_default {
                changed.set_script(Some(dir.join("hunt.ts")));
            } else {
                changed.members[0].assignment = Some(Assignment {
                    script: dir.join("hunt.ts"),
                    preset: None,
                });
            }
            assert!(
                super::start_saved_setup(
                    &changed,
                    saved,
                    StartMode::Continue,
                    Conflicts::Leave,
                    Attention::Background,
                    cx
                )
                .is_ok()
            );
            assert!(setup_done(&changed, cx).is_empty());
            assert!(setup_done(&original, cx).contains(&id("alt4")));
            let work = super::prepare_saved_setup(
                &original,
                saved,
                StartMode::Continue,
                Conflicts::Ask,
                cx,
            );
            assert!(work.is_ok_and(|work| work.runs.is_empty()));
        }
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn changing_the_script_preserves_stop_but_requires_new_completions(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("script-changed-mid-run", Some("Daily"), cx);
    let began = Instant::now() - Duration::from_secs(32 * 60);
    let read = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            let setup = manager.setup().unwrap();
            let work = super::prepare_saved_setup(
                setup,
                manager.accounts.as_ref().ok().unwrap(),
                StartMode::Continue,
                Conflicts::Leave,
                cx,
            );
            let starts = work.ok().unwrap().runs;
            let starts_alt4 = starts.iter().any(|run| run.account.id() == id("alt4"));
            let at_work = setup_activity(&manager.setups(), cx)
                .map(|(_, running, waiting)| (running, waiting))
                .collect::<Vec<_>>();
            (at_work, setup_done(setup, cx), starts_alt4)
        })
    };
    manager.update(cx, |manager, cx| start_run(manager, "Daily", began, cx));
    let (at_work, done, starts_alt4) = read(cx);
    assert_eq!(at_work, [(3, 1), (0, 0)]);
    assert_eq!(done, std::collections::HashSet::from([id("alt4")]));
    assert!(!starts_alt4);

    manager.update(cx, |manager, cx| {
        manager.set_setup_script(manager.id_of("Daily"), Some(dir.join("hunt.ts")), cx);
    });

    assert_eq!(read(cx), (at_work, Default::default(), true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn launches_before_a_window_opens_share_the_one_that_opens(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("opening", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        unfake(cx);
        let main = accounts(manager, &["main"]);
        manager.launch(main, cx);
        let alt8 = accounts(manager, &["alt8"]);
        manager.launch(alt8, cx);
    });
    cx.run_until_parked();
    let shared = cx.update(|_, cx| Client::home_window(&Home::Shared, cx));
    assert!(shared.is_some());
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);

    manager.update(cx, |manager, cx| {
        manager.start_setup(
            manager.id_of("Warlord farm"),
            StartMode::Fresh,
            Conflicts::Ask,
            None,
            cx,
        )
    });
    cx.run_until_parked();
    let setup = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert!(setup.is_some());
    assert_ne!(setup, shared);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_sent_to_two_opening_windows_runs_in_the_one_that_holds_it(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("two-homes", None, cx);
    init_client(&dir, cx);
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    manager.update(cx, |manager, cx| {
        unfake(cx);
        for home in [Home::Shared, farm_home(&dir)] {
            let main = accounts(manager, &["main"]);
            let calls = calls.clone();
            manager.act(
                main,
                Some(home),
                Attention::Front,
                cx,
                move |client, account, window, cx| {
                    calls.borrow_mut().push(window.window_handle().window_id());
                    client.launch(account, Attention::Front, window, cx);
                },
            );
        }
    });
    cx.run_until_parked();
    let calls = calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_set_to_open_in_a_new_window_launches_there_and_leaves_open_accounts_where_they_are(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("new-window", None, cx);
    init_client(&dir, cx);
    for home in [Home::Shared, farm_home(&dir)] {
        cx.update(|_, cx| Client::open(home, false, Attention::Front, cx).detach());
    }
    cx.run_until_parked();
    let window = |username: &str, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| Client::holding(&id(username), cx).map(|game| game.window_id()))
    };
    let start = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.start_setup(
                manager.id_of("Warlord farm"),
                StartMode::Fresh,
                Conflicts::Ask,
                None,
                cx,
            )
        });
        while window("alt2", cx).is_none() {
            assert!(cx.executor().tick());
        }
    };
    manager.update(cx, |manager, cx| {
        unfake(cx);
        let alone = accounts(manager, &["alt8", "main"]);
        manager.launch(alone, cx);
    });
    start(cx);
    let shared = cx
        .update(|_, cx| Client::home_window(&Home::Shared, cx))
        .unwrap()
        .window_id();
    let setup = window("alt2", cx).unwrap();
    assert_ne!(setup, shared);
    assert_eq!(window("main", cx), Some(shared));
    manager.update(cx, |manager, cx| {
        let alt2 = accounts(manager, &["alt2"]);
        manager.close_now(alt2, cx);
    });
    assert_eq!(window("alt2", cx), None);
    start(cx);
    assert_eq!(window("alt2", cx), Some(setup));
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);

    cx.update(|window, _| window.remove_window());
    drop(manager);
    let app = &mut cx.cx;
    app.run_until_parked();
    let held = |username: &str, app: &mut gpui::TestAppContext| {
        app.update(|cx| Client::holding(&id(username), cx).map(|game| game.window_id()))
    };
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    app.update(|cx| crate::tabs::setup::stop_saved_setup(farm, cx));
    assert_eq!(held("alt2", app), None, "stopping drops the queued launch");
    let Ok(started) = app.update(|cx| {
        super::start_saved_setup(
            farm,
            &saved,
            StartMode::Continue,
            Conflicts::Ask,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    assert_eq!(
        app.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    assert_eq!(held("alt2", app), Some(setup), "starting needs no Manager");
    std::fs::remove_dir_all(dir).unwrap();
}

fn start_until_its_window_opens(
    manager: &gpui::Entity<Manager>,
    setup: SetupId,
    cx: &mut gpui::VisualTestContext,
) {
    manager.update(cx, |manager, cx| {
        manager.start_setup(setup, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    while cx.update(|_, cx| setup_started(setup, cx).is_none()) {
        assert!(cx.executor().tick());
    }
}

impl Manager {
    fn rename(&mut self, id: SetupId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_setup(id, window, cx);
        let input = self.editing.as_ref().unwrap().name.clone();
        set_text(&input, name, cx);
        self.finish_edit(window, cx);
    }
}

#[gpui::test]
fn a_setup_renamed_while_its_window_opens_starts_in_that_window_again(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("rename-opening", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    start_until_its_window_opens(&manager, farm, cx);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.rename(farm, "Boss farm", window, cx)
        })
    });
    cx.run_until_parked();
    let home = Home::Setup {
        id: farm,
        name: "Boss farm".into(),
    };
    let opened = cx.update(|_, cx| Client::home_window(&home, cx)).unwrap();

    manager.update(cx, |manager, cx| {
        let members = accounts(manager, &["main", "alt2"]);
        manager.close_now(members, cx);
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(opened)
    );
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_deleted_while_a_window_opens_for_it_never_starts(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("delete-opening", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let mut start_then_delete = |name: &str| {
        let setup = manager.read_with(cx, |manager, _| manager.id_of(name));
        start_until_its_window_opens(&manager, setup, cx);
        cx.update(|window, cx| {
            manager.update(cx, |manager, cx| manager.delete_setup(setup, window, cx))
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let held = ROSTER
                .iter()
                .filter(|(username, ..)| Client::holding(&id(username), cx).is_some())
                .count();
            (held, Client::clients(cx).len())
        })
    };
    assert_eq!(start_then_delete("Warlord farm"), (0, 0));
    assert_eq!(start_then_delete("Daily"), (0, 1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_new_setup_never_starts_in_the_window_of_a_deleted_one_with_its_name(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("delete-recreate", None, cx);
    init_client(&dir, cx);
    let start = |setup: SetupId, cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            unfake(cx);
            let members = accounts(manager, &["main", "alt2"]);
            manager.close_now(members, cx);
            manager.start_setup(setup, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)).unwrap()
    };
    let deleted = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let old = start(deleted, cx);
    let created = cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.delete_setup(deleted, window, cx);
            let members = ["main", "alt2"].map(|username| Member {
                assignment: None,
                username: username.into(),
            });
            manager.create_setup(Some(dir.join("warlord.ts")), members.into(), window, cx);
            let created = manager.editing.as_ref().unwrap().setup;
            manager.rename(created, "Warlord farm", window, cx);
            manager.set_launch(created, |launch| launch.new_window = true, cx);
            created
        })
    });
    assert_ne!(created, deleted);
    assert_ne!(start(created, cx), old);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_only_replaces_the_jobs_confirmed_by_the_user(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-confirm-jobs", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    let farm = dir.join("warlord.ts");
    let running = |name: &str| {
        let state = ScriptState::test(dir.join(name).to_str().unwrap(), ScriptPhase::Running, None);
        let mut summary = Summary::test(Login::Online, Some(state));
        std::sync::Arc::make_mut(&mut summary.script).effective_inputs = Some(kills(500).into());
        Presence::Open(summary)
    };
    manager.update(cx, |m, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        cx.global_mut::<Fake>().presences = HashMap::from([
            (id("main"), running("hunt.ts")),
            (id("alt2"), running("warlord.ts")),
        ]);
        crate::script_inputs::save(&farm, kills(500), cx);
        m.start_current(cx);
    });
    for (expected, next) in [(1, None), (2, Some("daily.ts")), (2, None)] {
        cx.run_until_parked();
        cx.update(|window, cx| {
            manager.update(cx, |m, cx| {
                assert!(Client::clients(cx).is_empty());
                let prompt = m.confirm.as_ref().filter(|c| c.open).unwrap();
                let Ask::Start { conflicts, .. } = &prompt.ask else {
                    panic!()
                };
                assert_eq!(conflicts.names.len(), expected);
                if expected == 1 {
                    crate::script_inputs::save(&farm, kills(750), cx);
                } else if let Some(next) = next {
                    cx.global_mut::<Fake>()
                        .presences
                        .insert(id("main"), running(next));
                }
                m.confirm(true, window, cx);
            })
        });
    }
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(Client::clients(cx).len(), 1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_keeping_another_script_is_asked_about_replaced_or_left(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("conflicts", None, cx);
    cx.update(|_, cx| {
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        cx.set_global(Fake {
            presences: HashMap::from([(
                id("main"),
                online("main", "yulgar", "Enter", Some(hunting)),
            )]),
            finished: HashMap::new(),
        });
    });
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let mut runs = |conflicts| {
        cx.update(|_, cx| {
            super::prepare_saved_setup(farm, &saved, StartMode::Fresh, conflicts, cx)
                .map(|work| {
                    let runs = work.runs.iter();
                    runs.map(|run| (run.account.id(), run.replace))
                        .collect::<Vec<_>>()
                })
                .map_err(|unstartable| match unstartable {
                    Unstarted::Conflicts(conflicts) => conflicts.names,
                    _ => panic!("only the conflict can refuse this start"),
                })
        })
    };
    assert_eq!(runs(Conflicts::Ask), Err(vec!["main".to_owned()]));
    assert_eq!(
        runs(Conflicts::Replace),
        Ok(vec![(id("alt2"), false), (id("main"), true)])
    );
    assert_eq!(runs(Conflicts::Leave), Ok(vec![(id("alt2"), false)]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_with_eight_logins_reads_an_unchanged_accounts_file_once(cx: &mut gpui::TestAppContext) {
    use crate::accounts::READS;

    let (manager, cx, dir) = open_manager("launch-reads", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
    });
    cx.run_until_parked();
    let before = READS.get();
    manager.update(cx, |manager, cx| {
        manager.start_setup(
            manager.id_of("Daily"),
            StartMode::Fresh,
            Conflicts::Ask,
            None,
            cx,
        )
    });
    cx.run_until_parked();
    let game = cx
        .update(|_, cx| Client::home_window(&Home::Shared, cx))
        .unwrap();
    for _ in 0..8 {
        cx.update(|_, cx| {
            game.update(cx, |client, window, cx| client.take_turn(window, cx))
                .unwrap()
        });
        cx.run_until_parked();
    }
    let tabs = cx.update(|_, cx| TabRegistry::open_tabs(cx));
    assert_eq!(tabs, 8);
    assert_eq!(READS.get() - before, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_starts_a_setup_as_the_file_holds_it_and_says_when_it_cannot(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("saved-file", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let start = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        let started = cx.update(|_, cx| setup_started(farm, cx).is_some());
        (started, notice(&manager, cx))
    };
    let path = dir.join("accounts.json");
    let saved = std::fs::read(&path).unwrap();

    let mut without: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let setups = without["setups"].as_array_mut().unwrap();
    setups.retain(|setup| setup["name"] != "Warlord farm");
    std::fs::write(&path, without.to_string()).unwrap();
    let gone = "This setup is no longer in the saved setups.";
    assert_eq!(start(cx), (false, Some(gone.into())));

    std::fs::write(&path, "{").unwrap();
    let unreadable = "Couldn't read the saved setups.";
    assert_eq!(start(cx), (false, Some(unreadable.into())));

    std::fs::write(&path, saved).unwrap();
    assert_eq!(start(cx), (true, None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_says_when_the_saved_setup_has_no_script(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("no-script", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for setup in saved["setups"].as_array_mut().unwrap() {
        if setup["name"] == "Warlord farm" {
            setup.as_object_mut().unwrap().remove("script");
        }
    }
    std::fs::write(&path, saved.to_string()).unwrap();

    manager.update(cx, |manager, cx| {
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("This setup has no script. Choose one, then start again.")
    );
    assert_eq!(cx.update(|_, cx| setup_started(farm, cx)), None);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_chosen_script_that_cannot_be_saved_starts_nothing_and_the_manager_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("unkept", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let chosen = dir.join("chosen.ts");
    std::fs::write(&chosen, "export default function* () {}").unwrap();
    let blocked = block_replacement(dir.join("accounts.json"));

    manager.update(cx, |manager, cx| manager.start_with(farm, chosen, cx));
    cx.run_until_parked();
    let said = notice(&manager, cx).unwrap();
    assert!(said.starts_with("couldn't save the setups"), "{said}");
    assert_eq!(cx.update(|_, cx| setup_started(farm, cx)), None);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
    drop(blocked);
    std::fs::remove_dir_all(dir).unwrap();
}

const BROKEN: &str = "Army.\nexport default function* () {}";
const NEEDS_KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#;

#[gpui::test]
fn the_manager_refuses_a_script_that_is_broken_or_needs_inputs_and_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("unready", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let start_with = |source: &str, cx: &mut gpui::VisualTestContext| {
        let script = dir.join("farm.ts");
        std::fs::write(&script, source).unwrap();
        manager.update(cx, |manager, cx| {
            manager.set_setup_script(farm, Some(script), cx);
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        let started = cx.update(|_, cx| setup_started(farm, cx).is_some());
        let windows = cx.update(|_, cx| Client::clients(cx).len());
        (started, windows, notice(&manager, cx))
    };

    assert_eq!(
        start_with(BROKEN, cx),
        (
            false,
            0,
            Some(
                "This setup's script has an error, so it can't start. Open it in Scripts to see it."
                    .into()
            )
        )
    );
    assert_eq!(
        start_with(NEEDS_KILLS, cx),
        (
            false,
            0,
            Some("This setup's script inputs aren't ready. Set or recover them in Scripts, then start again.".into())
        )
    );
    cx.update(|_, cx| {
        let kills = serde_json::json!({ "kills": 5 });
        crate::script_inputs::save(&dir.join("farm.ts"), kills.as_object().unwrap().clone(), cx);
    });
    assert_eq!(start_with(NEEDS_KILLS, cx), (true, 1, None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_schedule_records_that_a_script_is_broken_or_needs_inputs_and_starts_nothing() {
    for (name, source, result) in [
        ("broken", BROKEN, "scriptBroken"),
        ("needs-inputs", NEEDS_KILLS, "needsInputs"),
    ] {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("unready-{name}"), &mut cx);
        std::fs::write(&scheduled.warlord, source).unwrap();
        assert_warlord_farm_never_starts(&scheduled, &mut cx);
        assert_eq!(
            scheduled.saved(scheduled.farm, "last"),
            serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": result })
        );
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
    }
}

#[test]
fn unavailable_dotnet_blocks_scheduled_manager_and_remote_starts() {
    use std::{env, fs, process::Command, thread};

    // Skua's runtime and home are process-wide.
    const CHILD: &str = "MIRA_TEST_SETUP_DOTNET";
    if env::var_os(CHILD).is_none() {
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let mut cx = gpui::TestAppContext::single();
    let scheduled = open_with_due_schedules("dotnet", &mut cx);
    let dir = &scheduled.dir;
    let resources = dir.join("Resources");
    crate::scripting::fake_skua_runner(&resources, "#!/bin/sh\nexit 150\n");
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            dir.join("private"),
            Default::default(),
            Default::default(),
        ),
        dir.clone(),
        dir.join("packages"),
        dir.join("cache"),
    );
    let runtime = dir.join("private");
    let saved = dir.join("saved-runtime");
    fs::rename(&runtime, &saved).unwrap();
    fs::write(&runtime, "blocked").unwrap();
    cx.update(|cx| {
        crate::windows::dotnet::init(cx);
        cx.set_reduce_motion(true);
    });
    let script = dir.join("Farm.cs");
    fs::write(&script, "public class Farm {}").unwrap();
    let farm = scheduled.farm;
    scheduled.save_setups(&[(farm, "Warlord farm", &script, &["main", "alt2"])]);
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(scheduled.saved(farm, "through"), "2026-12-10T05:02:00Z");
    assert_eq!(scheduled.saved(farm, "last")["result"], "dotnetUnavailable");

    let handle = cx.add_window(|window, cx| {
        window.activate_window();
        let mut manager = Manager::new(
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        );
        manager.dotnet =
            crate::windows::dotnet::Notice::watch(window, cx, |manager| &mut manager.dotnet);
        manager
    });
    let manager = cx.update(|cx| handle.entity(cx).unwrap());
    let mut window = gpui::VisualTestContext::from_window(handle.into(), &cx);
    window.simulate_accessibility_activation();
    let launch = |setup: bool, cx: &mut gpui::TestAppContext| {
        manager.update(cx, |manager, cx| {
            if setup {
                manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
            } else {
                manager.run(accounts(manager, &["alt2"]), script.clone(), cx);
            }
        });
        assert_warlord_farm_never_starts(&scheduled, cx);
    };
    for setup in [true, false] {
        launch(setup, &mut cx);
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        assert!(
            accessibility_tree(&mut window)
                .to_string()
                .contains("Retry")
        );
        assert_eq!(notice(&manager, &mut window), None);
    }
    let host = dir.join("Resources/skua/Mira.Skua.dll");
    fs::rename(&host, dir.join("host")).unwrap();
    for key in ["f6", "tab", "enter"] {
        window.simulate_keystrokes(key);
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
    }
    window.run_until_parked();
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let screen = accessibility_tree(&mut window).to_string();
    assert!(screen.contains("Reinstall Mira"), "{screen}");
    fs::rename(dir.join("host"), &host).unwrap();

    let search = window.update(|window, cx| {
        let search = manager.read(cx).search.focus_handle(cx);
        window.focus(&search, cx);
        search
    });
    window.simulate_keystrokes("f6");
    assert!(!window.update(|window, _| search.is_focused(window)));
    manager.update(&mut cx, |manager, cx| manager.refuse("Unrelated error", cx));
    fs::remove_file(&runtime).unwrap();
    fs::rename(&saved, &runtime).unwrap();
    futures::executor::block_on(crate::packages::dotnet::install_for_skua()).unwrap();
    window.executor().advance_clock(Duration::from_secs(1));
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    let screen = accessibility_tree(&mut window).to_string();
    assert!(!screen.contains("Retry"));
    assert!(screen.contains("Unrelated error"));
    assert!(window.update(|window, _| search.is_focused(window)));

    // A later C# script can restore the runtime before Manager receives the first failure.
    manager.update(&mut cx, |manager, cx| {
        manager.runtime_failed(
            crate::scripting::RuntimeFailure::Setup("Offline".into()),
            cx,
        );
    });
    assert!(
        notice(&manager, &mut window)
            .unwrap()
            .contains("Try starting again")
    );
    assert_warlord_farm_never_starts(&scheduled, &mut cx);

    for setup in [true, false] {
        manager.update(&mut cx, |manager, _| manager.notice = None);
        launch(setup, &mut cx);
        let message = notice(&manager, &mut window).unwrap();
        assert!(message.contains("Mira/dotnet/"), "{message}");
    }

    let mut sent = cx.update(|cx| {
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(dir, &phone, None, None, cx);
        crate::remote::start_fresh(farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(sent.reply(), Some(Err("DotnetUnavailable".into())));

    scheduled.save_setups(&[(farm, "Warlord farm", &scheduled.warlord, &["main", "alt2"])]);
    cx.update(|cx| {
        crate::schedules::init(
            scheduled.schedules.clone(),
            dir.join("accounts.json"),
            fixed_now,
            cx,
        );
    });
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    let last = cx.read(|cx| crate::schedules::planned(farm, cx).unwrap().last.unwrap());
    assert_eq!(last.result, crate::schedules::RunResult::DotnetUnavailable);
    cx.quit();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_schedule_saved_as_switched_off_starts_nothing_and_shows_no_schedule() {
    let mut cx = gpui::TestAppContext::single();
    let mut off = after_reset();
    off["enabled"] = serde_json::json!(false);
    let scheduled = open_with_schedules("switched-off", serde_json::json!({ "1": off }), &mut cx);
    let before = std::fs::read_to_string(&scheduled.schedules).unwrap();
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(
        cx.read(|cx| crate::schedules::planned(scheduled.farm, cx)),
        None
    );
    assert_eq!(
        std::fs::read_to_string(&scheduled.schedules).unwrap(),
        before
    );
    cx.quit();
    std::fs::remove_dir_all(&scheduled.dir).unwrap();
}

fn farm_home(dir: &std::path::Path) -> Home {
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    Home::Setup {
        id: saved.setup_named("Warlord farm").unwrap().id(),
        name: "Warlord farm".into(),
    }
}

fn start_farm(
    start: StartMode,
    attention: Attention,
    dir: &std::path::Path,
    cx: &mut gpui::VisualTestContext,
) -> gpui::WindowHandle<client::Client> {
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let Ok(started) = cx.update(|_, cx| {
        unfake(cx);
        super::start_saved_setup(farm, &saved, start, Conflicts::Ask, attention, cx)
    }) else {
        panic!("the setup should start");
    };
    assert_eq!(
        cx.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    cx.update(|_, cx| Client::home_window(&farm_home(dir), cx))
        .unwrap()
}

#[gpui::test]
fn a_background_start_opens_its_window_behind_the_client_in_use(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("background-window", None, cx);
    init_client(&dir, cx);
    let shared = cx.update(|_, cx| Client::open(Home::Shared, false, Attention::Front, cx));
    let shared = cx.foreground_executor().block_test(shared).unwrap();
    shared
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    let frontmost = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| client::frontmost(cx).map(|client| client.entity_id()))
    };
    let shared_client = cx.update(|_, cx| shared.entity(cx).unwrap().entity_id());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    assert_ne!(farm, shared);
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(farm)
    );
    assert_eq!(cx.update(|_, cx| cx.active_window()), Some(shared.into()));
    assert_eq!(frontmost(cx), Some(shared_client));

    farm.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let farm = start_farm(StartMode::Fresh, Attention::Front, &dir, cx);
    let farm_client = cx.update(|_, cx| farm.entity(cx).unwrap().entity_id());
    assert_eq!(frontmost(cx), Some(farm_client));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_start_shows_a_window_only_a_background_start_opened(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("reveal", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let active = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| cx.active_window());
    let manager = active(cx);
    assert!(manager.is_some());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    assert_eq!(active(cx), manager);
    start_farm(StartMode::Continue, Attention::Front, &dir, cx);
    assert_eq!(active(cx), Some(farm.into()));

    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    start_farm(StartMode::Continue, Attention::Front, &dir, cx);
    assert_eq!(
        active(cx),
        manager,
        "a window the user has seen stays where they left it"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_leaves_the_hidden_window_that_holds_it_hidden(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-hidden", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let active = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    manager.update(cx, |manager, cx| {
        let alt2 = accounts(manager, &["alt2"]);
        manager.close_now(alt2, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| Client::holding(&id("alt2"), cx)), None);
    assert_eq!(cx.update(|_, cx| cx.active_window()), active);
    assert!(!cx.update(|_, cx| TabRegistry::was_shown(farm.window_id(), cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_start_shows_the_hidden_window_that_holds_its_account(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("reveal-holder", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["setups"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name": "Hunt",
            "script": script("hunt.ts"),
            "members": [{ "username": "alt2" }],
        }));
    std::fs::write(&path, saved.to_string()).unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let manager = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    assert_eq!(cx.update(|_, cx| cx.active_window()), manager);
    let saved = Accounts::open(path).unwrap();
    let Ok(started) = cx.update(|_, cx| {
        super::start_saved_setup(
            saved.setup_named("Hunt").unwrap(),
            &saved,
            StartMode::Fresh,
            Conflicts::Replace,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    assert_eq!(
        cx.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(farm),
        "the account stays in the window that holds it"
    );
    assert_eq!(cx.update(|_, cx| cx.active_window()), Some(farm.into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_saved_setup_reports_whether_the_window_it_had_to_open_opened(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("saved-opening", None, cx);
    cx.update(|_, cx| unfake(cx));
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let start = |cx: &mut gpui::VisualTestContext| {
        let Ok(started) = cx.update(|_, cx| {
            super::start_saved_setup(
                farm,
                &saved,
                StartMode::Fresh,
                Conflicts::Ask,
                Attention::Front,
                cx,
            )
        }) else {
            panic!("the setup should start");
        };
        cx.foreground_executor().block_test(started)
    };
    assert_eq!(
        start(cx),
        DispatchOutcome::Unreached,
        "no game window opens before the client is set up"
    );

    init_client(&dir, cx);
    assert_eq!(start(cx), DispatchOutcome::Reached);
    let held = cx.update(|_, cx| Client::holding(&id("alt2"), cx));
    assert!(held.is_some());
    let setup = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert_eq!(held, setup);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_watching_dashboard_hears_when_a_stop_cancels_launches_still_waiting(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("cancel-launches", None, cx);
    cx.update(|_, cx| {
        client::init(
            dir.clone(),
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        )
    });
    manager.update(cx, |manager, cx| {
        unfake(cx);
        manager.change_setup(manager.id_of("Daily"), cx, |setup| {
            setup.remove(&[id("alt2")]);
        });
        let first = accounts(manager, &["alt8"]);
        manager.launch(first, cx);
    });
    cx.update(|window, _| window.remove_window());
    drop(manager);
    let app = &mut cx.cx;
    app.update(|cx| crate::remote::watch(&dir, cx));
    let waiting = |app: &mut gpui::TestAppContext| {
        app.run_until_parked();
        app.executor().advance_clock(Duration::from_millis(100));
        app.run_until_parked();
        let published = app.update(|cx| crate::remote::published(cx));
        let setups = &published["setups"];
        assert_eq!(setups[0]["name"], "Daily");
        assert!(setups[0].get("waiting").is_none());
        assert_eq!(setups[1]["name"], "Warlord farm");
        setups[1].clone()
    };
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();

    let Ok(started) = app.update(|cx| {
        super::start_saved_setup(
            farm,
            &saved,
            StartMode::Continue,
            Conflicts::Ask,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    assert_eq!(
        app.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    let first = waiting(app);
    assert_eq!(first["waiting"], 2);
    assert!(first["revision"].is_string());
    app.update(|cx| start_one(farm, &saved, cx));
    let restarted = waiting(app);
    assert_eq!(restarted["waiting"], 2);
    assert!(restarted["revision"].is_string());
    assert_ne!(first["revision"], restarted["revision"]);
    app.update(|cx| crate::tabs::setup::stop_saved_setup(farm, cx));
    let stopped = waiting(app);
    assert!(stopped.get("waiting").is_none());
    assert!(stopped.get("revision").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

struct Scheduled {
    dir: PathBuf,
    schedules: PathBuf,
    warlord: PathBuf,
    farm: SetupId,
}

impl Scheduled {
    fn saved(&self, setup: SetupId, field: &str) -> serde_json::Value {
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&self.schedules).unwrap()).unwrap();
        saved["setups"][schedule_key(setup)][field].clone()
    }

    fn tick_until_taken(&self, cx: &mut gpui::TestAppContext) {
        while self.saved(self.farm, "through") != "2026-12-10T05:02:00Z" {
            assert!(cx.executor().tick());
        }
    }

    fn script(&self, name: &str) -> PathBuf {
        let script = self.dir.join(name);
        std::fs::write(&script, "export default function* () {}").unwrap();
        script
    }

    fn save_setups(&self, setups: &[(SetupId, &str, &std::path::Path, &[&str])]) {
        let account = |username: &str| serde_json::json!({ "name": username, "username": username, "password": "saved" });
        let setups: Vec<_> = setups
            .iter()
            .map(|(id, name, script, members)| {
                let members: Vec<_> = members
                    .iter()
                    .map(|username| serde_json::json!({ "username": username }))
                    .collect();
                serde_json::json!({
                    "id": id,
                    "name": name,
                    "script": script,
                    "members": members,
                    "launch": { "newWindow": true },
                })
            })
            .collect();
        std::fs::write(
            self.dir.join("accounts.json"),
            serde_json::json!({
                "accounts": [account("main"), account("alt2"), account("alt3")],
                "setups": setups,
            })
            .to_string(),
        )
        .unwrap();
    }
}

fn edited_at_each_moment_before_its_scheduled_start(
    name: &str,
    arrange: impl Fn(&Scheduled),
    edit: impl Fn(&Scheduled, &mut gpui::App),
    check: impl Fn(&Scheduled, &mut gpui::TestAppContext),
) {
    for moment in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{moment}"), &mut cx);
        arrange(&scheduled);
        scheduled.tick_until_taken(&mut cx);
        for _ in 0..moment {
            assert!(cx.executor().tick());
        }
        let started = cx.read(|cx| setup_started(scheduled.farm, cx).is_some());
        if !started {
            cx.update(|cx| edit(&scheduled, cx));
            check(&scheduled, &mut cx);
        }
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if started {
            assert!(moment > 1);
            return;
        }
    }
}

fn assert_warlord_farm_never_starts(scheduled: &Scheduled, cx: &mut gpui::TestAppContext) {
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(setup_started(scheduled.farm, cx), None);
        assert_eq!(Client::holding(&id("main"), cx), None);
        assert_eq!(Client::holding(&id("alt2"), cx), None);
    });
}

fn schedule_key(setup: SetupId) -> String {
    serde_json::to_string(&setup).unwrap()
}

fn retired_farm() -> SetupId {
    SetupId::numbered(2)
}

fn after_reset() -> serde_json::Value {
    serde_json::json!({
        "trigger": { "kind": "reset" },
        "through": "2026-12-09T06:00:00Z",
    })
}

fn open_with_due_schedules(name: &str, cx: &mut gpui::TestAppContext) -> Scheduled {
    let setups = serde_json::json!({ "1": after_reset(), "2": after_reset() });
    open_with_schedules(name, setups, cx)
}

#[gpui::test]
fn due_schedules_wait_for_input_recovery_then_catch_up(cx: &mut gpui::TestAppContext) {
    let scheduled = open_with_due_schedules("input-recovery", cx);
    let before = std::fs::read(&scheduled.schedules).unwrap();
    let legacy = scheduled.dir.join("script-inputs.json");
    std::fs::write(&legacy, "{").unwrap();
    cx.update(|cx| crate::script_inputs::init(legacy.clone(), cx));

    assert_warlord_farm_never_starts(&scheduled, cx);
    assert_eq!(std::fs::read(&scheduled.schedules).unwrap(), before);

    struct RecoveryAlert;
    impl gpui::Render for RecoveryAlert {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::ParentElement as _;
            gpui::div().children(crate::windows::inputs_form::global_alert(cx))
        }
    }
    let (_, recovery) = cx.add_window_view(|_, _| RecoveryAlert);
    recovery.simulate_accessibility_activation();
    recovery.run_until_parked();
    let alert = accessibility_tree(recovery).to_string();
    assert!(alert.contains("Start fresh"));
    assert!(alert.contains("replace active work"));

    let (_manager, cx) = cx.add_window_view(|_, cx| {
        Manager::new(
            scheduled.dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        )
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let card = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            super::schedule::card_rows(
                &crate::schedules::planned(scheduled.farm, cx).unwrap(),
                crate::schedules::now(cx),
                crate::windows::clock::Hours::TwentyFour,
            )
        })
    };
    let screen = accessibility_tree(cx).to_string();
    assert!(screen.contains("Schedules paused"));
    assert!(screen.contains("View → Client, then View → Scripts"));
    assert!(screen.contains("Overdue runs"));
    assert_eq!(
        card(cx)[1],
        ("Next run", "Overdue · After recovery".into(), Tone::Warning)
    );

    std::fs::write(&legacy, "{}").unwrap();
    cx.update(|_, cx| {
        crate::script_inputs::Recovery::shown(&scheduled.warlord, cx).run(&scheduled.warlord, cx);
    });
    cx.run_until_parked();
    assert!(
        !accessibility_tree(cx)
            .to_string()
            .contains("Schedules paused")
    );
    assert_eq!(card(cx)[1].2, Tone::Neutral);
    assert_eq!(
        scheduled.saved(scheduled.farm, "last"),
        serde_json::json!({
            "at": "2026-12-10T05:02:00Z", "result": "started"
        })
    );
    std::fs::remove_dir_all(&scheduled.dir).unwrap();
}

#[test]
fn customized_schedules_keep_the_reason_a_member_could_not_start() {
    for (source, reason) in [
        (BROKEN, "scriptBroken"),
        (NEEDS_KILLS, "needsInputs"),
        (NEEDS_KILLS, "inputsUnreadable"),
    ] {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(reason, &mut cx);
        let path = scheduled.dir.join("accounts.json");
        let mut accounts = Accounts::open(path).unwrap();
        let script = scheduled.dir.join("override.ts");
        std::fs::write(&script, source).unwrap();
        accounts
            .edit_setup(scheduled.farm, |setup| {
                setup.members[0].assignment = Some(Assignment {
                    script,
                    preset: None,
                });
            })
            .unwrap();
        if reason == "inputsUnreadable" {
            let legacy = scheduled.dir.join("script-inputs.json");
            let folder = legacy.with_extension("d");
            let script = scheduled.dir.join("override.ts");
            std::fs::write(
                &legacy,
                serde_json::json!({(script.to_str().unwrap()): {"kills": 5}}).to_string(),
            )
            .unwrap();
            cx.update(|cx| crate::script_inputs::init(legacy.clone(), cx));
            let file = std::fs::read_dir(folder)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            std::fs::write(file, "{").unwrap();
            cx.update(|cx| crate::script_inputs::init(legacy, cx));
        }
        assert_warlord_farm_never_starts(&scheduled, &mut cx);
        assert_eq!(scheduled.saved(scheduled.farm, "last")["result"], reason);
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
    }
}

fn open_with_schedules(
    name: &str,
    setups: serde_json::Value,
    cx: &mut gpui::TestAppContext,
) -> Scheduled {
    let dir = std::env::temp_dir().join(format!("mira-manager-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let warlord = dir.join("warlord.ts");
    std::fs::write(&warlord, "export default function* () {}").unwrap();
    let path = dir.join("accounts.json");
    let account = |username: &str| serde_json::json!({ "name": username, "username": username, "password": "saved" });
    std::fs::write(
        &path,
        serde_json::json!({
            "accounts": [account("main"), account("alt2")],
            "setups": [{
                "id": 1,
                "name": "Warlord farm",
                "script": warlord,
                "members": [{ "username": "main" }, { "username": "alt2" }],
                "launch": { "newWindow": true },
            }],
        })
        .to_string(),
    )
    .unwrap();
    let schedules = dir.join("schedules.json");
    std::fs::write(
        &schedules,
        serde_json::json!({ "setups": setups }).to_string(),
    )
    .unwrap();
    let opened: chrono::DateTime<chrono::Utc> = "2026-12-10T05:03:00Z".parse().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        client::init(
            dir.clone(),
            path.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        cx.set_global(Fake {
            presences: HashMap::from([(
                id("main"),
                online("main", "yulgar", "Enter", Some(hunting)),
            )]),
            finished: HashMap::new(),
        });
        let executor = cx.background_executor().clone();
        let since = executor.now();
        crate::schedules::init(
            schedules.clone(),
            path.clone(),
            move || opened + (executor.now() - since),
            cx,
        );
    });
    let farm = Accounts::open(path)
        .unwrap()
        .setup_named("Warlord farm")
        .unwrap()
        .id();
    Scheduled {
        dir,
        schedules,
        warlord,
        farm,
    }
}

fn queued(
    username: &str,
    cx: &mut gpui::TestAppContext,
) -> Option<(gpui::WindowHandle<client::Client>, PathBuf)> {
    cx.read(|cx| {
        let account = id(username);
        let window = Client::holding(&account, cx)?;
        let states = Client::presences_across(&games(cx), [account.clone()], cx);
        Some((window, states[&account].queued()?.to_path_buf()))
    })
}

#[gpui::test]
fn a_due_schedule_starts_its_setup_with_no_manager_and_fires_again_when_next_due(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = open_with_due_schedules("scheduled", cx);
    let (dir, warlord, farm) = (
        scheduled.dir.clone(),
        scheduled.warlord.clone(),
        scheduled.farm,
    );
    let last = |setup: SetupId| scheduled.saved(setup, "last");
    let outcome = |at: &str, result: &str| serde_json::json!({ "at": at, "result": result });

    while queued("alt2", cx).is_none() {
        assert!(cx.executor().tick());
    }
    let home = cx
        .read(|cx| Client::home_window(&farm_home(&dir), cx))
        .unwrap();
    assert_eq!(queued("main", cx), Some((home, warlord.clone())));
    assert_eq!(queued("alt2", cx), Some((home, warlord)));
    cx.run_until_parked();
    assert_eq!(last(farm), outcome("2026-12-10T05:02:00Z", "started"));
    assert_eq!(
        last(retired_farm()),
        outcome("2026-12-10T05:02:00Z", "noSetup")
    );

    let to_next = Duration::from_secs(24 * 60 * 60 - 60);
    cx.executor()
        .advance_clock(to_next - Duration::from_secs(1));
    assert_eq!(last(farm), outcome("2026-12-10T05:02:00Z", "started"));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(last(farm), outcome("2026-12-11T05:02:00Z", "started"));
    assert_eq!(
        last(retired_farm()),
        outcome("2026-12-11T05:02:00Z", "noSetup")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn started_once_by_two_sources(
    name: &str,
    other: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut together = 0;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{ahead}"), &mut cx);
        cx.update(unfake);
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let started =
            |cx: &mut gpui::TestAppContext| cx.read(|cx| setup_started(scheduled.farm, cx));
        let late = started(&mut cx).is_some();
        let mut reached = other(&scheduled, &mut cx);
        let mut first = started(&mut cx);
        let mut landed = queued("alt2", &mut cx).is_some();
        while cx.executor().tick() {
            let now = started(&mut cx);
            assert!(
                first.is_none() || now == first || landed,
                "started again {ahead} ticks in, while its window was opening"
            );
            first = first.or(now);
            landed = queued("alt2", &mut cx).is_some();
        }
        assert!(landed && reached());
        assert!(cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_none()));
        assert_eq!(
            scheduled.saved(scheduled.farm, "last"),
            serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": "started" })
        );
        together += usize::from(started(&mut cx) == first);
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if late {
            break;
        }
    }
    assert!(together > 0, "the two starts never met");
}

#[test]
fn a_schedule_coming_due_as_the_manager_starts_the_same_setup_starts_it_once() {
    started_once_by_two_sources("manager-and-schedule", |scheduled, cx| {
        let path = scheduled.dir.join("accounts.json");
        let farm = scheduled.farm;
        let manager = cx.new(|cx| Manager::new(path, HeaderValue::from_static("test"), cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        let cx = cx.clone();
        Box::new(move || manager.read_with(&cx, |manager, _| manager.notice.is_none()))
    });
}

fn dashboard_farm(name: &str, cx: &mut gpui::TestAppContext) -> Scheduled {
    let scheduled = open_with_schedules(name, serde_json::json!({}), cx);
    cx.update(|cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(scheduled.dir.join("characters"), cx);
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
    });
    cx.run_until_parked();
    scheduled
}

#[gpui::test]
fn player_failure_on_every_member_refuses_dashboard_and_scheduled_starts(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = open_with_due_schedules("failed-members", cx);
    let mut sent = cx.update(|cx| {
        for name in ["main", "alt2"] {
            cx.global_mut::<Fake>()
                .presences
                .insert(id(name), signing_in(Login::Broken("Player stopped".into())));
        }
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
        crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, cx);
    assert_eq!(sent.reply(), Some(Err("PlayersFailed".into())));
    assert_eq!(
        scheduled.saved(scheduled.farm, "last")["result"],
        "unavailable"
    );
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_dashboard_start_refuses_a_replacement_while_reading_inputs(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-start-reuse", cx);
    let mut sent = cx.update(|cx| crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx));
    assert!(cx.executor().tick());
    assert_eq!(sent.reply(), None);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(replacement, "Warlord farm", &scheduled.warlord, &["alt3"])]);
    cx.run_until_parked();
    assert_eq!(sent.reply(), Some(Err("Gone".into())));
    assert_warlord_farm_never_starts(&scheduled, cx);
    cx.read(|cx| {
        assert_eq!(setup_started(replacement, cx), None);
        assert_eq!(Client::holding(&id("alt3"), cx), None);
    });
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_stale_dashboard_stop_is_refused_when_a_member_joins_manual_work(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = dashboard_farm("dashboard-stop-joined", cx);
    let saved = Accounts::open(scheduled.dir.join("accounts.json")).unwrap();
    let setup = saved.setup(scheduled.farm).unwrap();
    cx.update(|cx| start_one(setup, &saved, cx));
    cx.run_until_parked();
    let pending = queued("alt2", cx).unwrap();
    let mut stale = cx.update(|cx| {
        assert_eq!(super::setup_at_work(setup, cx), (0, 2));
        let stop = crate::remote::stop_setup(setup.id(), &setup.name, cx);
        pending
            .0
            .update(cx, |client, window, cx| {
                client.run_script(
                    saved.get(&id("alt2")).unwrap(),
                    JobRequest {
                        script: scheduled.warlord.clone(),
                        values: Default::default(),
                        replace: true,
                        claim: None,
                    },
                    Attention::Background,
                    window,
                    cx,
                );
            })
            .unwrap();
        assert_eq!(super::setup_at_work(setup, cx), (0, 1));
        stop
    });
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Stale".into())));
    assert!(queued("main", cx).is_some());
    let mut current = cx.update(|cx| crate::remote::stop_setup(setup.id(), &setup.name, cx));
    cx.run_until_parked();
    assert_eq!(current.reply(), Some(Ok(())));
    assert_eq!(queued("main", cx), None);
    assert_eq!(queued("alt2", cx), Some(pending));
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_stale_dashboard_stop_leaves_the_replacements_launch_queued(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-stop-reuse", cx);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(
        replacement,
        "Warlord farm",
        &scheduled.warlord,
        &["main", "alt3"],
    )]);
    let mut start = cx.update(|cx| crate::remote::start_fresh(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(start.reply(), Some(Ok(())));
    let pending = queued("alt3", cx).unwrap();
    assert_eq!(pending.1, scheduled.warlord);

    let mut stale = cx.update(|cx| crate::remote::stop_setup(scheduled.farm, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Gone".into())));
    assert_eq!(queued("alt3", cx), Some(pending.clone()));

    let saved = Accounts::open(scheduled.dir.join("accounts.json")).unwrap();
    let setup = saved.setup(replacement).unwrap();
    let mut stale = cx.update(|cx| {
        let stop = crate::remote::stop_setup(replacement, "Warlord farm", cx);
        start_one(setup, &saved, cx);
        stop
    });
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Stale".into())));
    assert_eq!(queued("alt3", cx), Some(pending));

    let mut current = cx.update(|cx| crate::remote::stop_setup(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(current.reply(), Some(Ok(())));
    assert_eq!(queued("alt3", cx), None);
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[test]
fn a_dashboard_start_and_a_schedule_coming_due_start_the_same_setup_once() {
    started_once_by_two_sources("dashboard-and-schedule", |scheduled, cx| {
        let mut sent = cx.update(|cx| {
            let phone = [("Phone", "https://phone.test", 0)];
            crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
            crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
        });
        Box::new(move || sent.reply() == Some(Ok(())))
    });
}

fn shown_by_a_front_start_at_each_moment_of_a_scheduled_one(
    name: &str,
    front: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut joined = 0;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{ahead}"), &mut cx);
        cx.update(unfake);
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let home = |cx: &mut gpui::TestAppContext| {
            cx.read(|cx| Client::home_window(&farm_home(&scheduled.dir), cx))
        };
        let late = home(&mut cx).is_some();
        let opening = cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_some());
        joined += usize::from(opening);
        let mut reached = front(&scheduled, &mut cx);
        cx.run_until_parked();
        let home = home(&mut cx).unwrap();
        assert!(reached());
        assert!(
            cx.read(|cx| TabRegistry::was_shown(home.window_id(), cx)),
            "left hidden by a start {ahead} ticks in"
        );
        if opening || late {
            assert_eq!(cx.update(|cx| cx.active_window()), Some(home.into()));
        }
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if late {
            break;
        }
    }
    assert!(joined > 0, "the front start never met the scheduled one");
    shown_after_a_window_change(name, front);
}

#[test]
fn a_manager_start_shows_the_window_a_scheduled_start_of_the_same_setup_is_opening() {
    shown_by_a_front_start_at_each_moment_of_a_scheduled_one("manager-reveals", |scheduled, cx| {
        let path = scheduled.dir.join("accounts.json");
        let farm = scheduled.farm;
        let manager = cx.new(|cx| Manager::new(path, HeaderValue::from_static("test"), cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        let cx = cx.clone();
        Box::new(move || manager.read_with(&cx, |manager, _| manager.notice.is_none()))
    });
}

#[test]
fn a_dashboard_start_shows_the_window_a_scheduled_start_of_the_same_setup_is_opening() {
    shown_by_a_front_start_at_each_moment_of_a_scheduled_one(
        "dashboard-reveals",
        |scheduled, cx| {
            let mut sent = cx.update(|cx| {
                let phone = [("Phone", "https://phone.test", 0)];
                crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
                crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
            });
            Box::new(move || sent.reply() == Some(Ok(())))
        },
    );
}

fn join_start(
    path: &std::path::Path,
    id: SetupId,
    attention: Attention,
    first: DispatchFuture,
    cx: &mut gpui::VisualTestContext,
) -> Result<DispatchFuture, Unstarted> {
    use crate::tabs::setup::{SavedSetup, SetupLaunchRequest, start_as_saved};

    let request = SetupLaunchRequest {
        setup: SavedSetup::Id(id),
        start: StartMode::Fresh,
        conflicts: Conflicts::Replace,
        attention,
        script: None,
    };
    let mut app = cx.to_async();
    let mut joining = std::pin::pin!(start_as_saved(path, request, |_| true, &mut app));
    assert!(joining.as_mut().now_or_never().is_none());
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    assert!(cx.update(|_, cx| join_saved_setup(id, cx).is_none()));
    cx.foreground_executor().block_test(joining)
}

#[gpui::test]
fn joining_an_opening_window_still_requires_a_saved_setup(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-missing", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    for (contents, unreadable) in [("{", true), (r#"{"accounts":[],"setups":[]}"#, false)] {
        let Ok(first) = cx.update(|_, cx| {
            super::start_saved_setup(
                farm,
                &saved,
                StartMode::Fresh,
                Conflicts::Ask,
                Attention::Background,
                cx,
            )
        }) else {
            panic!("the setup should start");
        };
        assert!(cx.update(|_, cx| join_saved_setup(farm.id(), cx).is_some()));
        std::fs::write(&path, contents).unwrap();
        let joined = join_start(&path, farm.id(), Attention::Front, first, cx);
        assert!(matches!(
            (unreadable, joined),
            (true, Err(Unstarted::Unreadable)) | (false, Err(Unstarted::Gone))
        ));
        cx.run_until_parked();
        let home = cx
            .update(|_, cx| Client::home_window(&home_of(farm), cx))
            .unwrap();
        assert!(!cx.update(|_, cx| TabRegistry::was_shown(home.window_id(), cx)));
        cx.update(|_, cx| home.update(cx, |_, window, _| window.remove_window()).ok());
        cx.run_until_parked();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn joining_an_opening_setup_rechecks_the_saved_preset(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-invalid-preset", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let first = cx.update(|_, cx| {
        unfake(cx);
        start_one(farm, &saved, cx);
        join_saved_setup(farm.id(), cx).unwrap().reached
    });
    let id = farm.id();
    saved
        .edit_setup(id, |setup| setup.preset = Some(uuid::Uuid::new_v4()))
        .unwrap();
    assert!(matches!(
        join_start(&path, id, Attention::Front, first, cx),
        Err(Unstarted::NeedsInputs(_))
    ));
    cx.run_until_parked();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn swapping_member_scripts_while_opening_starts_the_new_assignments(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-swap", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap().id();
    saved
        .edit_setup(farm, |setup| {
            setup.members[0].assignment = Some(Assignment {
                script: dir.join("hunt.ts"),
                preset: None,
            });
        })
        .unwrap();
    let original = saved.setup(farm).unwrap().clone();
    let first = cx.update(|_, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(saved.setup(farm).unwrap(), &saved, cx);
        join_saved_setup(farm, cx).unwrap()
    });
    saved
        .edit_setup(farm, |setup| {
            setup.members[1].assignment = setup.members[0].assignment.take();
        })
        .unwrap();
    let Ok(next) = join_start(
        &path,
        farm,
        Attention::Background,
        first.reached.clone(),
        cx,
    ) else {
        panic!("the edited setup should start");
    };
    assert!(!next.ptr_eq(&first.reached));
    assert_eq!(
        cx.foreground_executor().block_test(next),
        DispatchOutcome::Reached
    );
    assert_eq!(
        queued("main", &mut cx.cx).unwrap().1,
        dir.join("warlord.ts")
    );
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, dir.join("hunt.ts"));
    // A request still reading the original assignments must not join the superseded opening.
    cx.update(|_, cx| {
        let Ok(work) =
            super::prepare_saved_setup(&original, &saved, StartMode::Fresh, Conflicts::Replace, cx)
        else {
            panic!("the original assignments should still be valid");
        };
        assert!(!first.matches(&work, cx));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_preset_edit_during_opening_does_not_reuse_the_old_inputs(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("join-preset-edit", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let script = dir.join("warlord.ts");
    std::fs::write(&script, NEEDS_KILLS).unwrap();
    let farm = manager.update(cx, |manager, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        crate::script_inputs::edit(&script, cx, |i| i.create("Daily", kills(500)));
        let preset = crate::script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id;
        let farm = manager.id_of("Warlord farm");
        manager.change_setup(farm, cx, |s| {
            s.preset = preset;
            s.members.truncate(1);
        });
        farm
    });
    start_until_its_window_opens(&manager, farm, cx);
    let first = cx.update(|_, cx| {
        crate::script_inputs::edit(&script, cx, |i| i.presets[0].values = kills(750));
        join_saved_setup(farm, cx).unwrap().reached
    });
    let Ok(next) = join_start(&path, farm, Attention::Background, first.clone(), cx) else {
        panic!("the edited setup should start");
    };
    assert!(!next.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(next),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(script, Some(kills(750)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_superseded_opening_does_not_launch_a_removed_member(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("opening-removed", None, cx);
    init_client(&dir, cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let mut farm = saved.setup_named("Warlord farm").unwrap().clone();
    let first = cx.update(|_, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(&farm, &saved, cx);
        let first = join_saved_setup(farm.id(), cx).unwrap().reached;
        farm.members.truncate(1);
        assert!(
            super::start_saved_setup(
                &farm,
                &saved,
                StartMode::Continue,
                Conflicts::Ask,
                Attention::Background,
                cx
            )
            .is_ok()
        );
        first
    });
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    assert!(queued("main", &mut cx.cx).is_some());
    assert!(queued("alt2", &mut cx.cx).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_background_start_joins_the_window_that_opens_during_its_account_read(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("background-join", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let Ok(first) = cx.update(|_, cx| {
        super::start_saved_setup(
            farm,
            &saved,
            StartMode::Fresh,
            Conflicts::Ask,
            Attention::Background,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    let Ok(joined) = join_start(&path, farm.id(), Attention::Background, first.clone(), cx) else {
        panic!("the second start should join the opening window");
    };
    assert!(joined.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(joined),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    let home = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert!(!cx.update(|_, cx| TabRegistry::was_shown(home.unwrap().window_id(), cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

fn shown_after_a_window_change(
    name: &str,
    front: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut cx = gpui::TestAppContext::single();
    let scheduled = open_with_schedules(name, serde_json::json!({}), &mut cx);
    cx.update(unfake);
    let shared = cx.update(|cx| Client::open(Home::Shared, false, Attention::Background, cx));
    let shared = cx.foreground_executor().block_test(shared).unwrap();
    let path = scheduled.dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup(scheduled.farm).unwrap();
    let mut reached = front(&scheduled, &mut cx);
    let Ok(first) = cx.update(|cx| {
        super::start_saved_setup(
            farm,
            &saved,
            StartMode::Fresh,
            Conflicts::Ask,
            Attention::Background,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    let started = cx.read(|cx| setup_started(scheduled.farm, cx));
    saved
        .edit_setup(scheduled.farm, |setup| setup.launch.new_window = false)
        .unwrap();
    let app = cx.to_async();
    let mut reading = std::pin::pin!(Accounts::for_launch(&path, &app));
    assert!(reading.as_mut().now_or_never().is_none());
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    assert!(cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_none()));
    cx.foreground_executor()
        .block_test(reading)
        .unwrap()
        .unwrap();
    cx.run_until_parked();
    assert!(reached());
    cx.read(|cx| {
        assert_eq!(setup_started(scheduled.farm, cx), started);
        let home = Client::home_window(&farm_home(&scheduled.dir), cx).unwrap();
        assert!(TabRegistry::was_shown(home.window_id(), cx));
        assert!(!TabRegistry::was_shown(shared.window_id(), cx));
    });
    cx.quit();
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn reopening_mira_shows_a_window_only_a_scheduled_start_opened(cx: &mut gpui::TestAppContext) {
    let Scheduled { dir, .. } = open_with_due_schedules("reopen-hidden", cx);
    while queued("alt2", cx).is_none() {
        assert!(cx.executor().tick());
    }
    cx.run_until_parked();
    let home = cx
        .read(|cx| Client::home_window(&farm_home(&dir), cx))
        .unwrap();
    assert_eq!(cx.update(|cx| cx.active_window()), None);

    let reopened = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(reopened));
    assert_eq!(cx.windows(), [home.into()]);
    assert_eq!(cx.update(|cx| cx.active_window()), Some(home.into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_setup_deleted_before_its_scheduled_start_never_starts() {
    edited_at_each_moment_before_its_scheduled_start(
        "deleted",
        |_| {},
        |scheduled, cx| {
            scheduled.save_setups(&[]);
            crate::schedules::forget(scheduled.farm, cx).unwrap();
        },
        assert_warlord_farm_never_starts,
    );
}

#[test]
fn a_setup_renamed_before_its_scheduled_start_still_starts() {
    edited_at_each_moment_before_its_scheduled_start(
        "renamed",
        |_| {},
        |scheduled, _| {
            let members: &[&str] = &["main", "alt2"];
            scheduled.save_setups(&[(scheduled.farm, "Boss farm", &scheduled.warlord, members)]);
        },
        |scheduled, cx| {
            while queued("alt2", cx).is_none() {
                assert!(cx.executor().tick());
            }
            let warlord = Some(scheduled.warlord.clone());
            assert_eq!(queued("main", cx).map(|(_, script)| script), warlord);
            assert_eq!(queued("alt2", cx).map(|(_, script)| script), warlord);
            cx.run_until_parked();
            assert_eq!(
                scheduled.saved(scheduled.farm, "last"),
                serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": "started" })
            );
        },
    );
}

#[test]
fn a_deleted_setup_never_starts_when_a_scheduled_one_takes_its_name() {
    edited_at_each_moment_before_its_scheduled_start(
        "swapped",
        |scheduled| {
            scheduled.save_setups(&[
                (
                    scheduled.farm,
                    "Warlord farm",
                    &scheduled.warlord,
                    &["main", "alt2"],
                ),
                (
                    retired_farm(),
                    "Retired farm",
                    &scheduled.script("retired.ts"),
                    &["alt3"],
                ),
            ]);
        },
        |scheduled, cx| {
            scheduled.save_setups(&[(
                retired_farm(),
                "Warlord farm",
                &scheduled.script("retired.ts"),
                &["alt3"],
            )]);
            crate::schedules::forget(scheduled.farm, cx).unwrap();
        },
        assert_warlord_farm_never_starts,
    );
}

#[test]
fn a_setup_given_another_script_before_its_scheduled_start_runs_the_new_one() {
    edited_at_each_moment_before_its_scheduled_start(
        "rescripted",
        |_| {},
        |scheduled, _| {
            scheduled.save_setups(&[(
                scheduled.farm,
                "Warlord farm",
                &scheduled.script("legion.ts"),
                &["main", "alt2"],
            )]);
        },
        |scheduled, cx| {
            while queued("alt2", cx).is_none() {
                assert!(cx.executor().tick());
            }
            let legion = Some(scheduled.dir.join("legion.ts"));
            assert_eq!(queued("main", cx).map(|(_, script)| script), legion);
            assert_eq!(queued("alt2", cx).map(|(_, script)| script), legion);
        },
    );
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

#[gpui::test]
fn trying_again_loads_accounts_once_the_file_is_fixed(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("mira-manager-retry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("accounts.json");
    std::fs::write(&path, r#"{ "accounts": [], "setups": [], }"#).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        init_schedules(&dir, fixed_now, cx);
    });
    let (manager, cx) = cx.add_window_view(|window, cx| {
        let manager = Manager::new(path, HeaderValue::from_static("test"), cx);
        window.focus(&manager.focus, cx);
        manager
    });
    manager.update(cx, |manager, cx| manager.reload_accounts(cx));
    assert!(manager.read_with(cx, |manager, _| manager.accounts.is_err()));
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| window.is_action_available(&Find, cx)));

    write_accounts(&dir, &dir);
    manager.update(cx, |manager, cx| manager.reload_accounts(cx));
    assert_eq!(
        manager.read_with(cx, |manager, _| manager.account_list().len()),
        ROSTER.len()
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("main");
    assert_eq!(
        manager.read_with(cx, |manager, cx| manager.search.read(cx).text().to_owned()),
        "main"
    );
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

fn schedules_file(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(dir.join("schedules.json")).ok()
}

fn set_text(input: &gpui::Entity<mira_ui::primitives::Input>, text: &str, cx: &mut gpui::App) {
    input.update(cx, |input, cx| input.set_text(text.to_owned(), cx));
}

fn every_reset() -> crate::schedules::Trigger {
    crate::schedules::Trigger::Reset {
        days: crate::schedules::Days::default(),
    }
}

fn save_shown(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> (bool, Option<(Part, String)>) {
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    schedule_form(manager, cx, |form, _| {
        (
            form.open,
            form.error
                .clone()
                .map(|(part, text)| (part, text.to_string())),
        )
    })
}

fn schedule_form<R>(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
    edit: impl FnOnce(&mut super::ScheduleForm, &mut gpui::App) -> R,
) -> R {
    manager.update(cx, |manager, cx| {
        edit(manager.schedule.as_mut().unwrap(), cx)
    })
}

#[gpui::test]
fn a_new_schedule_starts_at_the_reset_on_every_day_and_saves_what_was_entered(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-new", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        manager.edit_schedule(daily, cx);
        daily
    });
    schedule_form(&manager, cx, |form, cx| {
        assert_eq!(form.kind, Kind::Reset);
        assert_eq!(form.days, chrono::WeekdaySet::ALL);
        assert_eq!(form.time.read(cx).text(), "");
        form.kind = Kind::Time;
        set_text(&form.time, "18:30", cx);
        form.days = [chrono::Weekday::Mon, chrono::Weekday::Fri]
            .into_iter()
            .collect();
    });
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"][schedule_key(daily)],
        serde_json::json!({
            "trigger": { "kind": "daily", "at": "18:30:00", "days": ["Mon", "Fri"] },
            "through": NOW,
        })
    );
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn first_reset_schedule_warns_when_inputs_are_unavailable(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-first-paused", None, cx);
    let legacy = dir.join("script-inputs.json");
    std::fs::write(&legacy, "{").unwrap();
    manager.update(cx, |manager, cx| {
        crate::script_inputs::init(legacy, cx);
        manager.edit_schedule(manager.id_of("Daily"), cx);
    });
    let hint = schedule_form(&manager, cx, |form, cx| {
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(
        hint.as_deref(),
        Some("Schedules paused until saved inputs are available.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_reset_choice_names_the_next_run_on_the_chosen_days(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-next-reset", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let saturday = crate::schedules::Trigger::Reset {
            days: crate::schedules::Days::of([chrono::Weekday::Sat].into_iter().collect()).unwrap(),
        };
        crate::schedules::save(daily, saturday, cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    let card = cx.read(|cx| {
        let planned = crate::schedules::planned(daily, cx).unwrap();
        super::schedule::card_rows(
            &planned,
            crate::schedules::now(cx),
            crate::windows::clock::Hours::Twelve,
        )[1]
        .clone()
    });
    assert_eq!(card.0, "Next run");
    let hint = schedule_form(&manager, cx, |form, cx| {
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(hint, Some(format!("Next run {}", card.1)));
    assert!(card.1.starts_with("Dec 12 at "), "{}", card.1);

    let hint = schedule_form(&manager, cx, |form, cx| {
        form.days = chrono::WeekdaySet::EMPTY;
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(hint, None);
    std::fs::remove_dir_all(dir).unwrap();
}

struct Refused {
    case: &'static str,
    kind: Kind,
    time: &'static str,
    no_days: bool,
    part: Part,
    message: &'static str,
}

#[gpui::test]
fn a_setup_left_with_no_accounts_can_still_open_its_schedule(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-empty", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
        let daily = manager.id_of("Daily");
        let accounts = manager.accounts.as_mut().ok().unwrap();
        accounts
            .edit_setup(daily, |setup| setup.members.clear())
            .unwrap();
        cx.notify();
    });
    cx.run_until_parked();

    let trigger = gpui::point(px(705.0), px(62.0));
    cx.simulate_mouse_move(trigger, None, gpui::Modifiers::none());
    cx.simulate_click(trigger, gpui::Modifiers::none());
    cx.run_until_parked();

    assert!(cx.debug_bounds("menu-panel").is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_dialog_refuses_each_bad_entry_and_leaves_the_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-refused", None, cx);
    manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
    });
    let before = schedules_file(&dir).unwrap();
    let time = |case, time| Refused {
        case,
        kind: Kind::Time,
        time,
        no_days: false,
        part: Part::Time,
        message: "Enter a time like 18:30 or 6:30 PM.",
    };
    let no_days = |case, kind| Refused {
        case,
        kind,
        time: "18:00",
        no_days: true,
        part: Part::Days,
        message: "Choose at least one day.",
    };
    let cases = [
        time("a time with one minute digit", "6:3"),
        time("a time with a space for a minute digit", "6: 3"),
        time("an hour past 23", "25:00"),
        time("an afternoon hour past 12", "13pm"),
        time("an hour alone", "18"),
        time("no time", ""),
        no_days("a time on no weekday", Kind::Time),
        no_days("a reset on no weekday", Kind::Reset),
    ];
    for Refused {
        case,
        kind,
        time,
        no_days,
        part,
        message,
    } in cases
    {
        manager.update(cx, |manager, cx| {
            manager.edit_schedule(manager.id_of("Daily"), cx)
        });
        schedule_form(&manager, cx, |form, cx| {
            form.kind = kind;
            if no_days {
                form.days = chrono::WeekdaySet::EMPTY;
            }
            set_text(&form.time, time, cx);
        });
        let shown = save_shown(&manager, cx);
        assert_eq!(shown, (true, Some((part, message.to_owned()))), "{case}");
        assert_eq!(schedules_file(&dir).unwrap(), before, "{case}");
        manager.update(cx, |manager, cx| manager.close_schedule(cx));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn any_text_in_the_time_field_is_taken_or_refused_and_save_never_crashes(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-time-any-text", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        crate::schedules::save(daily, every_reset(), cx).unwrap();
        daily
    });
    let before = schedules_file(&dir).unwrap();
    let long_digits = "1".repeat(10_000);
    let long_letters = "時".repeat(10_000);
    for written in [
        "6時",
        "🕕",
        "18時30分",
        "１８:３０",
        "18:３0",
        "6:30 ｐｍ",
        "6é",
        "1é30",
        "6:30\u{301}",
        "",
        " ",
        "\t ",
        ":",
        "pm",
        "\0",
        &long_digits,
        &long_letters,
    ] {
        manager.update(cx, |manager, cx| manager.edit_schedule(daily, cx));
        schedule_form(&manager, cx, |form, cx| {
            form.kind = Kind::Time;
            set_text(&form.time, written, cx);
        });
        let shown = save_shown(&manager, cx);
        assert_eq!(
            shown,
            (
                true,
                Some((Part::Time, "Enter a time like 18:30 or 6:30 PM.".to_owned()))
            ),
            "{written:?}"
        );
        assert_eq!(schedules_file(&dir).unwrap(), before, "{written:?}");
        manager.update(cx, |manager, cx| manager.close_schedule(cx));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_dialog_takes_a_time_written_each_common_way(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-time-forms", None, cx);
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
    for (written, saved) in [
        ("18:30", "18:30:00"),
        ("6:30", "06:30:00"),
        ("1830", "18:30:00"),
        ("6pm", "18:00:00"),
        ("6 pm", "18:00:00"),
        ("6:30pm", "18:30:00"),
        ("6:30 PM", "18:30:00"),
        ("6:30\u{202f}PM", "18:30:00"),
        ("6\u{a0}pm", "18:00:00"),
        ("12:15 am", "00:15:00"),
        ("12pm", "12:00:00"),
    ] {
        manager.update(cx, |manager, cx| manager.edit_schedule(daily, cx));
        schedule_form(&manager, cx, |form, cx| {
            form.kind = Kind::Time;
            set_text(&form.time, written, cx);
        });
        assert_eq!(save_shown(&manager, cx), (false, None), "{written}");
        let file: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
        assert_eq!(
            file["setups"][schedule_key(daily)]["trigger"]["at"],
            saved,
            "{written}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_scheduled_time_reads_in_the_hour_cycle_the_mac_uses(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-hour-cycle", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let at = chrono::NaiveTime::from_hms_opt(18, 30, 0).unwrap();
        let trigger = crate::schedules::Trigger::Daily {
            at,
            days: crate::schedules::Days::default(),
        };
        crate::schedules::save(daily, trigger, cx).unwrap();
        daily
    });
    let schedule = |hours, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(daily, cx).unwrap();
            super::schedule::card_rows(&planned, crate::schedules::now(cx), hours)[0]
                .1
                .clone()
        })
    };
    assert_eq!(
        schedule(crate::windows::clock::Hours::Twelve, cx),
        "Every day at 6:30 PM"
    );
    assert_eq!(
        schedule(crate::windows::clock::Hours::TwentyFour, cx),
        "Every day at 18:30"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn refused_saving(
    name: &str,
    setup: &str,
    arrange: impl FnOnce(&mut Manager, &std::path::Path, &mut Context<Manager>),
    cx: &mut gpui::TestAppContext,
) -> (bool, Option<(Part, String)>) {
    let (manager, cx, dir) = open_manager(name, None, cx);
    manager.update(cx, |manager, cx| arrange(manager, &dir, cx));
    let before = schedules_file(&dir);
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(manager.id_of(setup), cx)
    });
    let shown = save_shown(&manager, cx);
    assert_eq!(schedules_file(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
    shown
}

fn with_script(
    source: &'static str,
) -> impl FnOnce(&mut Manager, &std::path::Path, &mut Context<Manager>) {
    move |manager, dir, cx| {
        let script = dir.join("farm.ts");
        std::fs::write(&script, source).unwrap();
        manager.set_setup_script(manager.id_of("Warlord farm"), Some(script), cx);
    }
}

#[gpui::test]
fn saving_refuses_a_setup_with_no_script(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-no-script",
        "Warlord farm",
        |manager, _, cx| manager.set_setup_script(manager.id_of("Warlord farm"), None, cx),
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "Choose a script for this setup before scheduling it.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_a_skua_schedule_defers_the_runner_check_until_start(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-skua", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        manager.set_setup_script(farm, Some(script), cx);
        manager.edit_schedule(farm, cx);
        farm
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_some()));
    manager.update(cx, |manager, cx| {
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx)
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::SCRIPT_BROKEN));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_a_skua_schedule_checks_member_presets_without_inspecting_options(
    cx: &mut gpui::TestAppContext,
) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("schedule-skua-presets", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let (farm, preset) = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        script_inputs::edit(&script, cx, |inputs| inputs.create("Daily", kills(500)));
        let preset = script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id
            .unwrap();
        manager.change_setup(farm, cx, |setup| {
            setup.set_script(Some(script.clone()));
            setup.preset = Some(preset);
            setup.members[1].assignment = Some(Assignment {
                script,
                preset: Some(uuid::Uuid::new_v4()),
            });
        });
        manager.edit_schedule(farm, cx);
        (farm, preset)
    });
    let (open, error) = save_shown(&manager, cx);
    assert!(open);
    assert!(error.unwrap().1.contains("Preset missing"));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_none()));
    manager.update(cx, |manager, cx| {
        manager.close_schedule(cx);
        manager.change_setup(farm, cx, |setup| {
            setup.members[1].assignment.as_mut().unwrap().preset = Some(preset);
        });
        manager.edit_schedule(farm, cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_some()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_setup_whose_script_has_an_error(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving("schedule-broken", "Warlord farm", with_script(BROKEN), cx);
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "This setup's script has an error, so a scheduled run couldn't start. Open it in Scripts to see it.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_setup_whose_script_still_needs_inputs(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-needs-inputs",
        "Warlord farm",
        with_script(NEEDS_KILLS),
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "This setup's script inputs aren't ready, so a scheduled run couldn't start. Set them in Scripts first.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_setup_whose_saved_inputs_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-inputs-unreadable",
        "Warlord farm",
        |_, dir, cx| {
            let saved = dir.join("unreadable-inputs.json");
            std::fs::write(&saved, "{ not json").unwrap();
            crate::script_inputs::init(saved, cx);
        },
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "Saved script inputs can't be read, so a scheduled run couldn't start. Open Scripts to recover them.".into()
            ))
        )
    );
}

#[gpui::test]
fn closing_the_dialog_any_way_while_save_reads_the_script_saves_nothing(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-closed-mid-save", None, cx);
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
    for (case, kept) in [("cancel", true), ("remove", false)] {
        manager.update(cx, |manager, cx| {
            crate::schedules::save(daily, every_reset(), cx).unwrap();
            manager.edit_schedule(daily, cx);
        });
        let saved = schedules_file(&dir).unwrap();
        schedule_form(&manager, cx, |form, cx| {
            form.kind = Kind::Time;
            set_text(&form.time, "18:30", cx);
        });
        manager.update(cx, |manager, cx| {
            manager.save_schedule(cx);
            if kept {
                manager.close_schedule(cx);
            } else {
                manager.remove_schedule(cx);
            }
        });
        cx.run_until_parked();
        let expected = if kept {
            saved
        } else {
            "{\n  \"setups\": {}\n}\n".to_owned()
        };
        assert_eq!(schedules_file(&dir).unwrap(), expected, "{case}");
        assert!(
            manager.read_with(cx, |manager, _| !manager.dialog_open()),
            "{case}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_start_another_setup_with_a_shared_account_makes_at_the_same_moment(
    cx: &mut gpui::TestAppContext,
) {
    let shown = refused_saving(
        "schedule-clash",
        "Warlord farm",
        |manager, _, cx| {
            let mondays = crate::schedules::Trigger::Reset {
                days: crate::schedules::Days::of([chrono::Weekday::Mon].into_iter().collect())
                    .unwrap(),
            };
            crate::schedules::save(manager.id_of("Daily"), mondays, cx).unwrap();
        },
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::When,
                "main is also in Daily, which is scheduled to start at the same time.".into()
            ))
        )
    );
}

#[gpui::test]
fn setups_sharing_an_account_can_start_at_different_moments(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-no-clash", None, cx);
    let farm = manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
        let farm = manager.id_of("Warlord farm");
        manager.edit_schedule(farm, cx);
        farm
    });
    schedule_form(&manager, cx, |form, cx| {
        form.kind = Kind::Time;
        set_text(&form.time, "18:30", cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx)).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn renaming_a_setup_keeps_its_schedule_and_leaves_the_schedule_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-renamed", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let plan = every_reset();
        crate::schedules::save(daily, plan, cx).unwrap();
        daily
    });
    let schedules = dir.join("schedules.json");
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx));
    assert!(planned.is_some());
    std::fs::remove_file(&schedules).unwrap();

    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.rename(daily, "Dailies", window, cx)
        })
    });
    assert!(!schedules.exists(), "a rename writes no schedule file");
    assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), planned);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(saved.setup(daily).unwrap().name, "Dailies");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_schedule_stays_with_its_setup_when_an_earlier_setup_leaves_the_file(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-pinned", None, cx);
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        let plan = every_reset();
        crate::schedules::save(farm, plan, cx).unwrap();
        farm
    });
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["setups"].as_array_mut().unwrap().remove(0);
    std::fs::write(&path, saved.to_string()).unwrap();

    let reopened = Accounts::open(path).unwrap();
    assert_eq!(
        reopened.setup(farm).map(|setup| setup.name.as_str()),
        Some("Warlord farm")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_whose_setup_ids_cannot_be_saved_still_load_and_start_but_take_no_schedule(
    cx: &mut gpui::TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("mira-manager-unpinned-{}", std::process::id()));
    let locked = dir.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    write_scripts(&dir);
    let path = write_accounts(&locked, &dir);
    let before = std::fs::read(&path).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        crate::schedules::init(dir.join("schedules.json"), path.clone(), fixed_now, cx);
        client::init(
            dir.clone(),
            path.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
    });
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (manager, cx) = cx
        .add_window_view(|_, cx| Manager::new(path.clone(), HeaderValue::from_static("test"), cx));
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        farm
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::holding(&id("alt2"), cx).is_some()));

    let save_schedule = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.edit_schedule(farm, cx));
        schedule_form(&manager, cx, |form, cx| set_text(&form.time, "18:30", cx));
        manager.update(cx, |manager, cx| manager.save_schedule(cx));
        cx.run_until_parked();
        cx.read(|cx| crate::schedules::planned(farm, cx).is_some())
    };
    assert!(!save_schedule(cx));
    let refused = notice(&manager, cx).unwrap();
    assert!(
        refused.starts_with("couldn't save the schedule: couldn't save the setups' ids: "),
        "{refused}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!dir.join("schedules.json").exists());

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(save_schedule(cx));
    assert_eq!(notice(&manager, cx), None);
    assert_eq!(
        Accounts::open(path).unwrap().setup(farm).unwrap().name,
        "Warlord farm"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn schedule_warning(cx: &mut gpui::VisualTestContext) -> bool {
    cx.update(|window, _| window.debug_a11y_tree_json())
        .unwrap()
        .contains("unsaved")
}

#[gpui::test]
fn manager_warns_until_an_edited_schedule_is_saved(app: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-edit-retry", None, app);
    cx.simulate_accessibility_activation();
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        crate::schedules::save(daily, every_reset(), cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    let original = schedules_file(&dir).unwrap();
    let blocked = block_replacement(dir.join("schedules.json"));
    schedule_form(&manager, cx, |form, cx| {
        form.kind = Kind::Time;
        set_text(&form.time, "18:30", cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(schedule_warning(cx));
    assert_eq!(schedules_file(&dir).unwrap(), original);
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx)).unwrap();
    assert!(matches!(
        planned.trigger,
        crate::schedules::Trigger::Daily { .. }
    ));

    cx.update(|window, _| window.remove_window());
    drop(manager);
    let (_, cx) = app.add_window_view(|_, cx| {
        Manager::new(
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        )
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert!(schedule_warning(cx));
    drop(blocked);
    cx.executor().advance_clock(Duration::from_secs(1));
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"][schedule_key(daily)]["trigger"]["at"],
        "18:30:00"
    );
    assert!(!schedule_warning(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn manager_warns_when_removing_a_schedule_or_its_setup_leaves_the_schedule_on_disk(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-remove-retry", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
    for delete_setup in [false, true] {
        let blocked = cx.update(|window, cx| {
            crate::schedules::save(daily, every_reset(), cx).unwrap();
            let blocked = block_replacement(dir.join("schedules.json"));
            manager.update(cx, |manager, cx| {
                if delete_setup {
                    let accounts = manager.accounts.as_mut().ok().unwrap();
                    while let Some(account) = accounts.list().first() {
                        accounts.remove(&account.id()).unwrap();
                    }
                    manager.delete_setup(daily, window, cx);
                } else {
                    manager.edit_schedule(daily, cx);
                    manager.remove_schedule(cx);
                }
            });
            blocked
        });
        cx.run_until_parked();
        assert!(schedule_warning(cx), "delete setup: {delete_setup}");
        assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), None);
        manager.update(cx, |manager, cx| {
            manager.warn(super::Topic::Actions, super::UNAVAILABLE);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(schedule_warning(cx));
        drop(blocked);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(!schedule_warning(cx));
        assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
        let saved: serde_json::Value =
            serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
        assert_eq!(saved["setups"], serde_json::json!({}));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_a_schedule_deletes_it_from_the_file(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-removed", None, cx);
    let reset = every_reset();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        crate::schedules::save(manager.id_of("Daily"), reset, cx).unwrap();
        crate::schedules::save(farm, reset, cx).unwrap();
        farm
    });
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(manager.id_of("Daily"), cx)
    });
    manager.update(cx, |manager, cx| manager.remove_schedule(cx));
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        [&schedule_key(farm)]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_scheduled_run_updates_the_setup_card_and_glyph_on_its_own(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-card-updates", None, cx);
    cx.update(|_, cx| {
        cx.set_global(Fake {
            presences: HashMap::new(),
            finished: HashMap::new(),
        });
    });
    let at = fixed_now() + chrono::TimeDelta::minutes(1);
    let local = |at: chrono::DateTime<chrono::Utc>| {
        at.with_timezone(&chrono::Local)
            .format("%b %-d at %H:%M")
            .to_string()
    };
    let daily = at.with_timezone(&chrono::Local).time();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        crate::schedules::save(
            farm,
            crate::schedules::Trigger::Daily {
                at: daily,
                days: crate::schedules::Days::default(),
            },
            cx,
        )
        .unwrap();
        farm
    });
    cx.run_until_parked();
    let rows = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(farm, cx).unwrap();
            super::schedule::card_rows(
                &planned,
                crate::schedules::now(cx),
                crate::windows::clock::Hours::TwentyFour,
            )
        })
    };
    let schedule = format!("Every day at {}", daily.format("%H:%M"));
    assert_eq!(
        rows(cx),
        [
            ("Schedule", schedule.clone(), Tone::Neutral),
            ("Next run", local(at), Tone::Neutral),
        ]
    );
    assert!(cx.debug_bounds("scheduled-Warlord farm").is_some());

    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(
        rows(cx),
        [
            ("Schedule", schedule, Tone::Neutral),
            (
                "Next run",
                local(at + chrono::TimeDelta::days(1)),
                Tone::Neutral
            ),
            (
                "Last run",
                format!("Setup not found · {}", local(at)),
                Tone::Danger
            ),
        ]
    );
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

fn accessibility_tree(cx: &mut gpui::VisualTestContext) -> serde_json::Value {
    serde_json::from_str(
        &cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap(),
    )
    .unwrap()
}

#[gpui::test]
fn player_failure_disables_run_unless_a_healthy_account_is_selected(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("failed-selection", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    cx.simulate_accessibility_activation();
    manager.update(cx, |manager, cx| {
        let (mut fake, _) = fake(Scene::MidRun, Instant::now(), &dir);
        fake.presences.insert(
            id("main"),
            signing_in(Login::Broken("Player stopped".into())),
        );
        cx.set_global(fake);
        manager.checked.insert(id("main"));
        cx.notify();
    });
    let run_focusable = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        let tree = accessibility_tree(cx);
        let button = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|node| node["aria"]["label"] == "Run script")
            .unwrap();
        button["aria"]["on_action"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|action| action == "Focus"))
    };
    assert!(!run_focusable(cx));
    manager.update(cx, |manager, cx| {
        manager.checked.insert(id("alt2"));
        cx.notify();
    });
    assert!(run_focusable(cx));
    manager.update(cx, |manager, cx| {
        manager.run(manager.checked_accounts(), dir.join("hunt.ts"), cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        let Ask::Run { targets, .. } = &manager.confirm.as_ref().unwrap().ask else {
            panic!("replacing the healthy account's script should ask first");
        };
        assert_eq!(targets, &[id("alt2")]);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

fn announced(cx: &mut gpui::VisualTestContext) -> Option<String> {
    let tree = accessibility_tree(cx);
    let node = tree["active_descendant_focus"].as_str()?;
    tree["nodes"][node]["aria"]["label"]
        .as_str()
        .map(str::to_owned)
}

#[gpui::test]
fn a_screen_reader_hears_only_the_tab_strip_that_holds_focus(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("a11y-active-descendant", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert_eq!(announced(cx), None);

    let daily = gpui::point(px(100.0), px(136.0));
    cx.simulate_mouse_move(daily, None, gpui::Modifiers::none());
    cx.simulate_click(daily, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| m.view == View::Setup(m.id_of("Daily"))));
    assert_eq!(announced(cx).as_deref(), Some("Daily"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn notice(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    manager.read_with(cx, |manager, _| {
        manager
            .notice
            .as_ref()
            .map(|notice| notice.text.to_string())
    })
}

#[gpui::test]
fn an_action_that_finishes_fine_keeps_an_error_shown_while_it_ran(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-while-acting", None, cx);
    std::fs::write(dir.join("broken-inputs.json"), "{ not json").unwrap();
    cx.update(|_, cx| crate::script_inputs::init(dir.join("broken-inputs.json"), cx));
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        let alt8 = accounts(manager, &["alt8"]);
        manager.run(alt8, script("hunt.ts"), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(super::INPUTS_UNREADABLE)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_older_action_finishing_fine_keeps_a_newer_ones_failure_until_the_next_action(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("notice-out-of-order", None, cx);
    let (older, older_done) = futures::channel::oneshot::channel();
    let (newer, newer_done) = futures::channel::oneshot::channel();
    manager.update(cx, |manager, cx| {
        let older_done =
            cx.background_spawn(
                async move { older_done.await.unwrap_or(DispatchOutcome::Unreached) },
            );
        let newer_done =
            cx.background_spawn(
                async move { newer_done.await.unwrap_or(DispatchOutcome::Unreached) },
            );
        manager.report(older_done, cx);
        manager.report(newer_done, cx);
    });
    newer.send(DispatchOutcome::Unreached).unwrap();
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
    older.send(DispatchOutcome::Reached).unwrap();
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
    manager.update(cx, |manager, cx| manager.launch(Vec::new(), cx));
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_save_stays_through_actions_until_a_later_save_succeeds(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.move_member(manager.id_of("Daily"), 0, 1, cx)
    });
    let failed = notice(&manager, cx).expect("the locked accounts file cannot be replaced");
    assert!(failed.starts_with("couldn't save the setups"), "{failed}");
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        manager.stop_now(super::Stop::Accounts(Vec::new()), cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), Some(failed));
    drop(blocked);
    manager.update(cx, |manager, cx| {
        manager.move_member(manager.id_of("Daily"), 0, 1, cx)
    });
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_the_account_form_clears_an_earlier_save_error(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-form-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.move_member(manager.id_of("Daily"), 0, 1, cx)
    });
    assert!(notice(&manager, cx).is_some());
    drop(blocked);
    manager.update(cx, |manager, cx| {
        let alt8 = accounts(manager, &["alt8"]).remove(0);
        manager.edit(Some(&alt8), cx);
        manager.save(cx);
    });
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
async fn a_closing_player_finishes_saving_before_its_account_can_move_or_be_removed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{shared_objects, worker::Worker};
    use std::{fs, sync::mpsc};

    cx.executor().allow_parking();
    let (manager, cx, dir) = open_manager("closing-player", None, cx);
    let root = dir.join("characters");
    let storage = shared_objects::seed(&root.join("alt8"));
    let (finish, pending) = mpsc::channel();
    let (released, joined) = tokio::sync::oneshot::channel::<()>();
    cx.update(|_, cx| {
        account_settings::init(root.clone(), cx);
        let folder = storage.clone();
        TabRegistry::track(
            Worker::spawn("player", move || {
                pending.recv_timeout(Duration::from_secs(5)).unwrap();
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("options.sol"), "saved").unwrap();
            })
            .unwrap(),
            released,
            Some((storage, tokio::sync::watch::channel(()).1)),
            cx,
        );
    });
    manager.update(cx, |manager, cx| {
        let account = accounts(manager, &["alt8"]).remove(0);
        manager.remove(&account.id(), cx);
        assert_eq!(accounts(manager, &["alt8"]), [account.clone()]);
        manager.edit(Some(&account), cx);
        set_text(&manager.form.as_ref().unwrap().username, "renamed", cx);
        manager.save(cx);
        assert_eq!(accounts(manager, &["alt8"]), [account]);
    });
    finish.send(()).unwrap();
    let _ = joined.await;
    manager.update(cx, |manager, cx| manager.save(cx));
    let saved = shared_objects::seed(&root.join("renamed")).join("options.sol");
    assert_eq!(fs::read_to_string(saved).unwrap(), "saved");
    assert!(!root.join("alt8").exists());
    manager.update(cx, |manager, cx| manager.remove(&id("renamed"), cx));
    assert!(!root.join("renamed").exists());
    fs::remove_dir_all(dir).unwrap();
}

fn overlapping_setups(
    name: &str,
    cx: &mut gpui::TestAppContext,
    check: impl FnOnce(&[Setup; 2], &Accounts, &gpui::Entity<Manager>, &mut gpui::VisualTestContext),
) {
    let (manager, cx, dir) = open_manager(name, Some("Daily"), cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        Client::open(Home::Shared, false, Attention::Front, cx).detach();
    });
    cx.run_until_parked();
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let setups = ["Daily", "Warlord farm"].map(|name| {
        let mut setup = saved.setup_named(name).unwrap().clone();
        setup.members.truncate(1);
        setup.launch.new_window = false;
        setup
    });
    check(&setups, &saved, &manager, cx);
    std::fs::remove_dir_all(dir).unwrap();
}

fn start_one(setup: &Setup, saved: &Accounts, cx: &mut gpui::App) {
    let started = super::start_saved_setup(
        setup,
        saved,
        StartMode::Fresh,
        Conflicts::Ask,
        Attention::Background,
        cx,
    );
    assert!(started.is_ok());
}

fn open_main(cx: &mut gpui::App) -> gpui::Entity<crate::windows::PlayerView> {
    Client::holding(&id("main"), cx)
        .unwrap()
        .update(cx, |client, _, _| {
            let [tab] = client.views().try_into().expect("one tab opened");
            tab
        })
        .unwrap()
}

#[gpui::test]
fn setup_stop_keeps_the_other_setups_launch_on_the_same_account(cx: &mut gpui::TestAppContext) {
    overlapping_setups("overlap", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let work = |cx: &gpui::App| {
                (
                    super::setup_at_work(first, cx),
                    super::setup_at_work(second, cx),
                )
            };
            start_one(first, saved, cx);
            start_one(second, saved, cx);
            assert_eq!(work(cx), ((0, 1), (0, 1)));
            crate::tabs::setup::stop_saved_setup(second, cx);
            assert_eq!(work(cx), ((0, 1), (0, 0)));
            assert!(Client::holding(&id("main"), cx).is_some());
            crate::tabs::setup::stop_saved_setup(first, cx);
            assert!(Client::holding(&id("main"), cx).is_none());

            start_one(first, saved, cx);
            start_one(second, saved, cx);
            crate::tabs::setup::stop_saved_setup(first, cx);
            assert_eq!(work(cx), ((0, 0), (0, 1)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
            crate::tabs::setup::stop_saved_setup(second, cx);
            assert!(tab.read(cx).script.entries().is_empty());
        });
    });
}

#[gpui::test]
fn setup_stop_during_an_account_read_only_withdraws_the_requested_job(
    cx: &mut gpui::TestAppContext,
) {
    use crate::accounts::READS;

    overlapping_setups("overlap-read", cx, |[first, second], saved, _, cx| {
        let before = READS.get();
        cx.update(|_, cx| {
            start_one(first, saved, cx);
            start_one(second, saved, cx);
        });
        while READS.get() == before {
            assert!(cx.executor().tick());
        }
        cx.update(|_, cx| {
            assert_eq!(TabRegistry::open_tabs(cx), 0);
            crate::tabs::setup::stop_saved_setup(first, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let entries = open_main(cx).read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
            assert_eq!(super::setup_at_work(second, cx), (0, 1));
        });
        assert_eq!(READS.get() - before, 1);
    });
}

#[gpui::test]
fn setup_job_changing_script_keeps_its_login_position(cx: &mut gpui::TestAppContext) {
    overlapping_setups("changed-script", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let main = id("main");
            start_one(first, saved, cx);
            let game = Client::holding(&main, cx).unwrap();
            game.update(cx, |client, window, cx| {
                client.launch(
                    saved.get(&id("alt2")).unwrap(),
                    Attention::Background,
                    window,
                    cx,
                );
            })
            .unwrap();
            let mut changed = first.clone();
            changed.script.clone_from(&second.script);
            start_one(&changed, saved, cx);
            assert_eq!(game.read(cx).unwrap().waiting(&main), Some((1, 2)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
        });
    });
}

#[gpui::test]
fn setup_stop_follows_a_waiting_entry_into_the_tab_and_spares_the_other_entry(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups(
        "stop-after-transfer",
        cx,
        |[first, second], saved, manager, cx| {
            cx.update(|_, cx| {
                start_one(second, saved, cx);
                start_one(first, saved, cx);
                manager.update(cx, |manager, cx| manager.stop_setup(cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let tab = open_main(cx);
                assert_eq!(tab.read(cx).script.entries().len(), 2);
                manager.update(cx, |manager, cx| manager.confirm(true, window, cx));
                let entries = tab.read(cx).script.entries();
                assert_eq!(entries.len(), 1);
                assert_eq!(Some(&entries[0].script), second.script.as_ref());
                assert!(tab.read(cx).script.status().playing);
            });
        },
    );
}

#[gpui::test]
fn setup_stop_confirmation_expires_on_a_fresh_run_even_when_the_entry_is_reused(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("stale-stop", cx, |[first, _], saved, manager, cx| {
        cx.update(|window, cx| {
            start_one(first, saved, cx);
            manager.update(cx, |manager, cx| {
                manager.stop_setup(cx);
                assert!(manager.confirm.as_ref().unwrap().open);
            });
            start_one(first, saved, cx);
            manager.update(cx, |manager, cx| manager.confirm(true, window, cx));
            assert_eq!(super::setup_at_work(first, cx), (0, 1));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            assert_eq!(tab.read(cx).script.entries().len(), 1);
        });
    });
}

#[gpui::test]
fn stopping_a_setup_keeps_a_tab_login_bound_to_its_original_tab(cx: &mut gpui::TestAppContext) {
    use crate::{automation::sign_in::Status, domain::player::Identity};

    overlapping_setups("tab-login", cx, |[setup, _], saved, _, cx| {
        cx.update(|_, cx| start_one(setup, saved, cx));
        cx.run_until_parked();
        let game = cx.update(|_, cx| {
            let tab = open_main(cx);
            let game = Client::holding(&id("main"), cx).unwrap();
            crate::tabs::setup::stop_saved_setup(setup, cx);
            tab.update(cx, |tab, cx| tab.signed_in(Status::Offline, cx));
            assert!(Client::log_in(&tab, cx));
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, |queue| {
                    queue.add("own.ts".into(), crate::script_inputs::Values::new());
                });
            });
            start_one(setup, saved, cx);
            assert_eq!(super::setup_at_work(setup, cx), (0, 1));
            crate::tabs::setup::stop_saved_setup(setup, cx);
            assert!(game.read(cx).unwrap().waiting(&id("main")).is_some());

            let player = Identity {
                name: "alt1".into(),
                guild: None,
                level: Some(100),
                class: None,
            };
            tab.update(cx, |tab, cx| {
                tab.signed_in(
                    Status::Online {
                        server: None,
                        player,
                    },
                    cx,
                );
            });
            game
        });
        game.update(cx, |client, window, cx| client.take_turn(window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(Client::holding(&id("alt1"), cx), Some(game));
            assert_eq!(TabRegistry::open_tabs(cx), 1);
            assert!(Client::holding(&id("main"), cx).is_none());
        });
    });
}

#[gpui::test]
fn setup_stop_releases_only_its_share_of_a_script_and_preserves_an_explicit_login(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("share-login", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let mut second = second.clone();
            second.script.clone_from(&first.script);
            for login in [false, true] {
                start_one(first, saved, cx);
                start_one(&second, saved, cx);
                let main = id("main");
                let game = Client::holding(&main, cx).unwrap();
                if login {
                    game.update(cx, |client, window, cx| {
                        client.launch(saved.get(&main).unwrap(), Attention::Front, window, cx);
                    })
                    .unwrap();
                }
                crate::tabs::setup::stop_saved_setup(first, cx);
                assert_eq!(super::setup_at_work(first, cx), (0, 0));
                assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                assert_eq!(Client::holding(&main, cx), Some(game));
                crate::tabs::setup::stop_saved_setup(&second, cx);
                assert_eq!(Client::holding(&main, cx).is_some(), login);
            }
        });
    });
}

#[gpui::test]
fn setup_job_removing_a_member_releases_only_its_share_of_the_launch(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups(
        "remove-member",
        cx,
        |[first, second], saved, manager, cx| {
            cx.update(|_, cx| {
                let mut second = second.clone();
                second.script.clone_from(&first.script);
                let main = id("main");
                let account = saved.get(&main).unwrap();
                for shared in [true, false] {
                    start_one(first, saved, cx);
                    if shared {
                        start_one(&second, saved, cx);
                    }
                    manager.update(cx, |manager, cx| {
                        manager.toggle_member(first.id(), account, cx);
                    });
                    assert_eq!(Client::holding(&main, cx).is_some(), shared);
                    if shared {
                        assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                        crate::tabs::setup::stop_saved_setup(&second, cx);
                        assert!(Client::holding(&main, cx).is_none());
                    }
                    manager.update(cx, |manager, cx| {
                        manager.toggle_member(first.id(), account, cx);
                    });
                    assert_eq!(super::setup_at_work(first, cx), (0, 0));
                }
            });
        },
    );
}

#[gpui::test]
fn setup_job_only_leaves_the_queue_once_its_removal_is_saved(cx: &mut gpui::TestAppContext) {
    overlapping_setups(
        "failed-removal",
        cx,
        |[first, second], saved, manager, cx| {
            cx.update(|window, cx| {
                let main = id("main");
                start_one(first, saved, cx);
                start_one(second, saved, cx);
                let blocked = block_replacement(saved.path());
                manager.update(cx, |manager, cx| {
                    manager.toggle_member(first.id(), saved.get(&main).unwrap(), cx);
                });
                assert_eq!(super::setup_at_work(first, cx), (0, 1));
                drop(blocked);
                manager.update(cx, |manager, cx| {
                    manager.delete_setup(first.id(), window, cx)
                });
                assert_eq!(super::setup_at_work(second, cx), (0, 1));
                crate::tabs::setup::stop_saved_setup(second, cx);
                assert!(Client::holding(&main, cx).is_none());
            });
        },
    );
}

#[gpui::test]
fn setup_stop_before_a_second_start_reads_accounts_does_not_cancel_the_new_run(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("restart-opening", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let first = cx.update(|_, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(farm, &saved, cx);
        let first = join_saved_setup(farm.id(), cx).unwrap().reached;
        crate::tabs::setup::stop_saved_setup(farm, cx);
        first
    });
    let Ok(restarted) = join_start(&path, farm.id(), Attention::Background, first.clone(), cx)
    else {
        panic!("the setup should start again");
    };
    assert!(!restarted.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(restarted),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(super::setup_at_work(farm, cx), (0, 2));
        crate::tabs::setup::stop_saved_setup(farm, cx);
        assert_eq!(super::setup_at_work(farm, cx), (0, 0));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn setup_stop_while_the_window_opens_withdraws_the_launch(cx: &mut gpui::TestAppContext) {
    let (_manager, cx, dir) = open_manager("withdraw-opening", None, cx);
    init_client(&dir, cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let setup = saved.setup_named("Warlord farm").unwrap();
    cx.update(|_, cx| {
        unfake(cx);
        start_one(setup, &saved, cx);
        assert_eq!(super::setup_at_work(setup, cx), (0, 2));
        crate::tabs::setup::stop_saved_setup(setup, cx);
        assert!(join_saved_setup(setup.id(), cx).is_none());
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(super::setup_at_work(setup, cx), (0, 0));
        assert!(Client::holding(&id("main"), cx).is_none());
        assert!(Client::holding(&id("alt2"), cx).is_none());
    });
    std::fs::remove_dir_all(dir).unwrap();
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

#[gpui::test]
fn per_member_presets_are_validated_together_and_frozen_before_opening_tabs(
    cx: &mut gpui::TestAppContext,
) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("member-presets", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    let farm = dir.join("warlord.ts");
    let hunt = dir.join("hunt.ts");
    for path in [&farm, &hunt] {
        std::fs::write(
            path,
            r#"export const inputs = {
                kills: {type: "number", label: "Kills", min: 1},
                buy: {type: "boolean", label: "Buy", default: false}
            };"#,
        )
        .unwrap();
    }
    let id = manager.read_with(cx, |m, _| m.id_of("Warlord farm"));
    let alt = manager.update(cx, |m, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for (script, count) in [(&farm, 500), (&hunt, 300)] {
            script_inputs::edit(script, cx, |i| i.create("Daily", kills(count)));
            script_inputs::save(script, kills(750), cx);
        }
        let daily = script_inputs::inputs(&farm, cx).unwrap().selected_preset_id;
        let alt = script_inputs::inputs(&hunt, cx).unwrap().selected_preset_id;
        m.change_setup(id, cx, |s| {
            s.preset = daily;
            s.members[1].assignment = Some(Assignment {
                script: hunt.clone(),
                preset: Some(uuid::Uuid::new_v4()),
            });
        });
        m.start_setup(id, StartMode::Fresh, Conflicts::Ask, None, cx);
        alt
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::clients(cx).is_empty()));
    let message = notice(&manager, cx).unwrap();
    assert!(
        message.contains("alt2")
            && message.contains("hunt.ts")
            && message.contains("Choose another preset")
    );
    assert!(
        Accounts::open(dir.join("accounts.before-presets.json"))
            .unwrap()
            .setups()
            .iter()
            .all(|setup| !setup.customized())
    );
    manager.update(cx, |m, cx| {
        m.change_setup(id, cx, |s| {
            s.members[1].assignment.as_mut().unwrap().preset = alt
        });
        m.start_setup(id, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    while cx.update(|_, cx| setup_started(id, cx).is_none()) {
        assert!(cx.executor().tick());
    }
    cx.update(|_, cx| script_inputs::edit(&farm, cx, |i| i.presets[0].values = kills(900)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        Client::home_window(&farm_home(&dir), cx)
            .unwrap()
            .update(cx, |client, window, cx| client.take_turn(window, cx))
            .unwrap()
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let jobs = client.read_with(cx, |client, cx| {
        client
            .views()
            .into_iter()
            .flat_map(|view| view.read(cx).script.entries())
            .map(|e| (e.script, e.values.unwrap()))
            .collect::<HashMap<_, _>>()
    });
    assert_eq!(jobs[&farm]["kills"], 500);
    assert_eq!(jobs[&hunt]["kills"], 300);
    assert_eq!(jobs[&hunt]["buy"], false);
    assert_eq!(
        cx.update(|_, cx| script_inputs::values(&farm, cx).unwrap()),
        kills(750)
    );
    std::fs::remove_dir_all(dir).unwrap();
}
