mod sidebar;

use super::*;
use crate::{
    tabs::presence::{Login, Place, ScriptState, Summary},
    windows::{
        glance::Glance,
        shown_tab::{tab_menu, title_bar},
    },
};

#[test]
fn snapshot_dotnet_download() {
    use crate::{
        packages::dotnet::RuntimeState,
        windows::dotnet::{Notice, test_runtime},
    };
    let folder = crate::test_support::scratch("client-dotnet");
    mira_ui::snapshot_with(
        "client-dotnet",
        size(px(920.), px(566.)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            test_runtime(
                RuntimeState::Downloading {
                    received: 11_000_000,
                    total: 33_000_000,
                },
                cx,
            );
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.watch_notices(window, cx);
            });
            client
        },
        Notice::measure,
    );
}

#[test]
fn snapshot_restarting_scripts() {
    use crate::{
        tabs::queue::QueuedJobId,
        windows::{LaunchNotice, dotnet::Notice},
    };
    let folder = crate::test_support::scratch("client-restarting");
    mira_ui::snapshot_with(
        "client-restarting",
        size(px(920.), px(566.)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let skipped = "A scheduled run took priority on 1 account.".to_owned();
            LaunchNotice::restarting(3, [QueuedJobId::next()].into(), Some(skipped), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.watch_notices(window, cx);
            });
            client
        },
        Notice::measure,
    );
}

#[test]
fn snapshot_hotkey_status() {
    let folder = std::env::temp_dir().join("mira-hotkey-status-snapshot");
    std::fs::create_dir_all(&folder).unwrap();
    mira_ui::snapshot(
        "hotkey-status",
        gpui::size(px(640.0), px(300.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.show_status("Infinite range", true, cx)
            });
            cx.new(|_| Shown(client))
        },
    );
}

#[test]
fn snapshot_mode_switch() {
    let folder = crate::test_support::scratch("client-switch-mode");
    mira_ui::snapshot(
        "client-switch-mode",
        size(px(920.0), px(568.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.closing = Some(Closing {
                    open: true,
                    target: CloseTarget::Switch {
                        view: cx.entity_id(),
                        account: AccountId::of("Artix"),
                        lite: true,
                        script: SwitchScript::Restart(Instant::now()),
                    },
                });
            });
            cx.new(|_| Shown(client))
        },
    );
}

#[test]
fn snapshot_mode_switch_conflict() {
    use crate::{ruffle::Runtime, windows::dotnet::Notice};

    let folder = tempfile::tempdir().unwrap();
    mira_ui::snapshot_with(
        "client-switch-conflict",
        size(px(920.), px(400.)),
        |window, cx| {
            settings::init(folder.path().join("settings.json"), cx);
            crate::accounts::install_from(folder.path(), cx);
            account_settings::init(folder.path().join("characters"), cx);
            let client = Client::empty_for_tests(folder.path(), cx);
            client.update(cx, |client, cx| {
                let saved = hold_player(client, Runtime::detached(), window, cx);
                saved.update(cx, |tab, cx| {
                    tab.adopt(&account("Artix"), Queue::default(), cx);
                    tab.signed_in(ConnectionStatus::LoggedOut, cx);
                });
                let manual = hold_player(client, Runtime::detached_lite(), window, cx);
                manual.update(cx, |tab, cx| {
                    tab.captured_login = Some(AccountId::of("Artix"));
                    tab.signed_in(online_as("Artix"), cx);
                });
                client.sidebar.open = true;
                client.select(1, window, cx);
                client.request_switch(manual.entity_id(), window, cx);
            });
            client
        },
        Notice::measure,
    );
}

#[test]
fn snapshot_close_running_scripts() {
    for (name, window) in [
        ("client-close-running-tab", false),
        ("client-close-window", true),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot(name, gpui::size(px(920.0), px(568.0)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.closing = Some(if window {
                    Closing::window(12)
                } else {
                    Closing::tab(cx.entity_id())
                });
            });
            cx.new(|_| Shown(client))
        });
    }
}

#[test]
fn snapshot_bar_updates() {
    use crate::updates::UpdateState;
    use semver::Version;
    let update = |state: &str| {
        let next = Version::new(0, 2, 0);
        match state {
            "available" | "collapsed" => UpdateState::available_preview(next, None),
            "downloading" => UpdateState::downloading_preview(next, 0.4),
            "ready" => UpdateState::ready_preview(next),
            _ => UpdateState::available_preview(next, Some("Couldn’t download Mira 0.2.0".into())),
        }
    };
    for state in [
        "available",
        "downloading",
        "ready",
        "download-failed",
        "collapsed",
    ] {
        let folder = crate::test_support::scratch(&format!("client-update-{state}"));
        mira_ui::snapshot(
            &format!("client-update-{state}"),
            gpui::size(px(720.0), px(360.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                cx.set_global(crate::updates::UpdateController::preview(update(state)));
                let client = Client::empty_for_tests(&folder, cx);
                if state != "collapsed" {
                    client.update(cx, |client, _| client.sidebar.open = true);
                }
                cx.new(|_| Shown(client))
            },
        );
    }
}

#[test]
fn snapshot_sidebar_update_card() {
    use crate::updates::{CURRENT, UpdateState};
    let folder = crate::test_support::scratch("client-update-card");
    mira_ui::snapshot_with(
        "client-update-card",
        gpui::size(px(1080.0), px(420.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            cx.set_global(crate::updates::UpdateController::preview(
                UpdateState::available_preview(
                    semver::Version::new(CURRENT.major, CURRENT.minor + 1, 0),
                    None,
                ),
            ));
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, _| client.sidebar.open = true);
            cx.new(|_| Shown(client))
        },
        |cx, owner| {
            let closed = cx.capture_screenshot(owner).unwrap();
            let (right, bottom) = cx
                .update_window(owner, |_, window, cx| {
                    (
                        Sidebar::saved(cx).full_width(window, cx.theme()).as_f32(),
                        window.viewport_size().height.as_f32(),
                    )
                })
                .unwrap();
            sidebar::hover(right - 20.0, bottom - 20.0)(cx, owner);
            cx.advance_clock(std::time::Duration::from_secs(1));
            cx.update_window(owner, |_, window, _| window.refresh())
                .unwrap();
            cx.run_until_parked();
            let open = cx.capture_screenshot(owner).unwrap();
            let x = open.width() / 3;
            assert!(
                (0..open.height()).any(|y| open.get_pixel(x, y) != closed.get_pixel(x, y)),
                "the update card did not open"
            );
            sidebar::hover(right + 37.0, bottom - 22.0)(cx, owner);
        },
    );
}

fn playing(script: &str, phase: ScriptPhase, minutes: u64) -> Summary {
    let since = Instant::now() - Duration::from_secs(minutes * 60);
    let place = Place {
        server: Some("Twig".into()),
        area: None,
        cell: None,
    };
    Summary {
        place: Some(place),
        ..Summary::test(
            Login::Online,
            Some(ScriptState::test(script, phase, Some(since))),
        )
    }
}

fn doing(activity: &str, summary: Summary) -> Summary {
    Summary {
        activity: Some(activity.to_owned().into()),
        ..summary
    }
}

fn failed(message: &str) -> ScriptPhase {
    ScriptPhase::Failed(message.into())
}

fn tab_rows(
    view: EntityId,
    tabs: impl IntoIterator<Item = (&'static str, Summary)>,
) -> Vec<TabRow> {
    tabs.into_iter()
        .enumerate()
        .map(|(index, (title, summary))| TabRow {
            number: index + 1,
            view,
            title: title.into(),
            glance: Glance::open(&summary, Some("Which quest first?"), Instant::now()),
            unseen: false,
            hint: None,
        })
        .collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "black stands in for the game beside the sidebar"
)]
fn rows_in_a_sidebar(theme: &Theme, rows: Vec<TabRow>) -> impl IntoElement + use<> {
    let face = theme.clone();
    div()
        .size_full()
        .window_text(theme)
        .bg(gpui::black())
        .child(
            div()
                .w(theme.layout.sidebar)
                .h_full()
                .bg(theme.frame)
                .child(
                    Tabs::new("sessions", "Tabs", rows.len(), move |index| {
                        let row = &rows[index];
                        let (view, title) = (row.view, row.title.clone());
                        let tab = row.tab(&face).context_menu(move |_, cx| {
                            row_menu(&WeakEntity::new_invalid(), view, &title, cx)
                        });
                        if row.hint.is_some() {
                            return tab;
                        }
                        tab.on_close(|_, _| {})
                    })
                    .vertical()
                    .selected(0)
                    .on_move(|_, _, _, _| {}),
                ),
        )
}

struct Rows(fn(EntityId) -> Vec<TabRow>);

impl Render for Rows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        rows_in_a_sidebar(cx.theme(), self.0(cx.entity_id()))
    }
}

struct Changing(Vec<Summary>);

impl Render for Changing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.0.iter().map(|summary| ("Artix", summary.clone()));
        let rows = tab_rows(cx.entity_id(), tabs);
        rows_in_a_sidebar(cx.theme(), rows)
    }
}

impl Changing {
    fn set(
        tab: usize,
        to: Summary,
        cx: &mut gpui::HeadlessAppContext,
        owner: gpui::AnyWindowHandle,
    ) {
        cx.update_window(owner, |root, _, cx| {
            root.downcast::<Changing>().unwrap().update(cx, |tabs, cx| {
                tabs.0[tab] = to;
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn mark_edges(mira_ui::Frame { image, .. }: &mira_ui::Frame) -> [u32; 4] {
    let bare = image.get_pixel(18, 34).0[1];
    let inked: Vec<_> = (18..60)
        .flat_map(|x| (34..62).map(move |y| (x, y)))
        .filter(|&(x, y)| image.get_pixel(x, y).0[1].abs_diff(bare) > 12)
        .collect();
    let columns = || inked.iter().map(|&(x, _)| x);
    let lines = || inked.iter().map(|&(_, y)| y);
    [
        columns().min().unwrap(),
        columns().max().unwrap() + 1,
        lines().min().unwrap(),
        lines().max().unwrap() + 1,
    ]
}

fn starting() -> Summary {
    Summary::test(Login::Loading(None), None)
}

fn running() -> Summary {
    playing("/s/daily.ts", ScriptPhase::Running, 14)
}

fn offline() -> Summary {
    Summary::test(Login::LoggedOut, None)
}

fn needs_you() -> Summary {
    Summary::test(Login::Failed("wrong password".into()), None)
}

#[test]
fn a_tab_mark_morphs_between_its_shapes() {
    use mira_ui::{FRAME, motion::MORPH};

    for (name, from, to) in [
        ("tab-mark-gathers", starting(), offline()),
        ("tab-mark-gathers-loud", starting(), needs_you()),
        ("tab-mark-opens", offline(), starting()),
        ("tab-mark-opens-loud", needs_you(), starting()),
        ("tab-mark-runs", starting(), running()),
        ("tab-mark-stops", running(), offline()),
    ] {
        let recording = mira_ui::record(
            name,
            size(px(240.0), px(64.0)),
            MORPH * 2,
            |_, cx| cx.new(|_| Changing(vec![from])),
            |cx, owner| Changing::set(0, to, cx, owner),
        );
        for frame in &recording.frames {
            assert_eq!(
                mark_edges(frame),
                [32, 48, 42, 58],
                "{name} changed size at {:?}",
                frame.at
            );
        }
        let moving = recording.frames.iter().filter(|f| f.changed > 0).count();
        assert!(moving > 8, "{name} jumped within {moving} frames");
        assert!(recording.settled_at() <= MORPH + FRAME * 2);
        assert_eq!(
            recording.frames.last().unwrap().callbacks,
            0,
            "{name} asks for no frames at rest"
        );
    }
}

#[test]
fn a_tab_mark_turns_around_from_the_frame_it_shows() {
    use mira_ui::motion::MORPH;

    for to in [needs_you, running, offline] {
        mira_ui::observe(
            size(px(240.0), px(64.0)),
            Duration::ZERO,
            |_, cx| cx.new(|_| Changing(vec![offline()])),
            |cx, owner| {
                let mark = |cx: &mut gpui::HeadlessAppContext| {
                    let shown = cx.capture_screenshot(owner).unwrap();
                    let scale = shown.width() / 240;
                    (0..14 * scale)
                        .flat_map(|x| (0..14 * scale).map(move |y| (x, y)))
                        .map(|(x, y)| *shown.get_pixel(12 * scale + x, 17 * scale + y))
                        .collect::<Vec<_>>()
                };
                let resting = mark(cx);
                Changing::set(0, starting(), cx, owner);
                cx.advance_clock(MORPH / 2);
                cx.update_window(owner, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                let halfway = mark(cx);
                assert!(halfway != resting, "the ring is opening");
                Changing::set(0, to(), cx, owner);
                assert!(mark(cx) == halfway, "the mark jumped when it turned around");
                cx.advance_clock(MORPH);
                cx.update_window(owner, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                assert!(mark(cx) != halfway, "the mark went on to its new shape");
            },
        );
    }
}

#[test]
fn a_tab_mark_out_of_view_asks_for_no_frames() {
    use mira_ui::motion::MORPH;

    for (tab, moves) in [(0, true), (3, false)] {
        let changing = mira_ui::observe(
            size(px(240.0), px(64.0)),
            MORPH,
            |_, cx| cx.new(|_| Changing(vec![starting(); 4])),
            |cx, owner| Changing::set(tab, offline(), cx, owner),
        );
        let frames: usize = changing.frames.iter().map(|f| f.callbacks).sum();
        assert_eq!(frames > 0, moves, "tab {tab} asked for {frames} frames");
    }
}

fn one_row(view: EntityId) -> Vec<TabRow> {
    let artix = doing(
        "18/50 Bone Dust",
        playing("/s/daily.ts", ScriptPhase::Running, 14),
    );
    tab_rows(view, [("Artix", artix)])
}

fn long_rows(view: EntityId) -> Vec<TabRow> {
    const SCRIPT: &str = "/s/legion-revenant-fealty-and-exalted-crown-farm.ts";
    let full = failed(
        "couldn't join house-12345678, the room is full and the fallback room house-12345679 \
         is full too\n  at farm (legion-revenant.ts:12)",
    );
    let mut rows = tab_rows(
        view,
        [
            (
                "The Legendary Hero Of Battleon And Beyond",
                playing(SCRIPT, ScriptPhase::Running, 11 * 60 + 59),
            ),
            (
                "xXx_SuperLongUsernameWithoutAnySpaces_xXx",
                playing(SCRIPT, full.clone(), 59),
            ),
            ("a", playing("/s/a.ts", full, 59)),
            (
                "Alina",
                doing(
                    "2,146/10,000 Dark Spirit Orbs for the Blinding Light of Destiny",
                    playing("/s/legion-revenant.ts", ScriptPhase::Running, 125),
                ),
            ),
            (
                "Wwwwwwwwwwwwwwwwwwwwwwwwwwwwww",
                Summary::test(Login::LoggedOut, None),
            ),
        ],
    );
    rows[1].glance.behind = 12;
    rows
}

fn long_rows_with_shortcuts(view: EntityId) -> Vec<TabRow> {
    let mut rows = long_rows(view);
    for (row, keys) in rows.iter_mut().zip(["⌘1", "⌘2", "⌘3", "⌘4", "⌘5"]) {
        row.hint = Some(keys.into());
    }
    rows
}

fn every_status(view: EntityId) -> Vec<TabRow> {
    use ScriptPhase::{Finished, Held, NeedsInput, Queued, Running, Stopped, Stopping};
    let signing_in =
        |login: Login| Summary::test(login, Some(ScriptState::test("/s/larvae.ts", Queued, None)));
    let mut rows = tab_rows(
        view,
        [
            ("Drakath", playing("/s/void-aura.ts", NeedsInput, 2)),
            (
                "Nulgath",
                playing("/s/larvae.ts", failed("bank is full"), 3),
            ),
            (
                "Beleen",
                signing_in(Login::Disconnected(Relogin::GaveUp(
                    "no server list".into(),
                ))),
            ),
            (
                "Robina",
                Summary::test(Login::Failed("wrong password".into()), None),
            ),
            ("Yulgar", Summary::test(Login::ChooseServer, None)),
            ("Artix", playing("/s/daily.ts", Running, 14)),
            (
                "Zhoom",
                doing("7/30 Void Aura", playing("/s/void-aura.ts", Running, 41)),
            ),
            (
                "Alina",
                doing(
                    "2,146/10,000 Dark Spirit Orbs",
                    playing("/s/legion-revenant.ts", Running, 125),
                ),
            ),
            ("Memet", playing("/s/hunt.ts", Queued, 0)),
            ("Twilly", signing_in(Login::LoggingIn { attempt: 2, of: 4 })),
            ("Nythera", Summary::test(Login::Loading(Some(46)), None)),
            ("Aranx", playing("/s/hunt.ts", Held, 0)),
            ("Lynaria", playing("/s/hunt.ts", Stopping, 1)),
            ("Galanoth", playing("/s/dragon-slayer.ts", Finished, 20)),
            ("Valencia", playing("/s/daily.ts", Finished, 60)),
            ("Cysero", playing("/s/hunt.ts", Stopped, 125)),
            ("Warlic", Summary::test(Login::Online, None)),
            ("New tab", Summary::test(Login::LoggedOut, None)),
        ],
    );
    let galanoth = rows.iter_mut().find(|row| row.title == "Galanoth").unwrap();
    galanoth.unseen = true;
    rows
}

#[test]
fn snapshot_session_statuses() {
    mira_ui::snapshot(
        "session-statuses",
        gpui::size(px(208.0), px(914.0)),
        |_, cx| cx.new(|_| Rows(every_status)),
    );
}

#[test]
fn a_row_shows_its_state_until_hover_swaps_it_for_close() {
    mira_ui::snapshot_with(
        "session-statuses-hover",
        gpui::size(px(208.0), px(350.0)),
        |_, cx| cx.new(|_| Rows(every_status)),
        |cx, owner| {
            fn tinted(width: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> usize {
                let scale = width / 208;
                (100 * scale..200 * scale)
                    .flat_map(|x| (60 * scale..84 * scale).map(move |y| (x, y)))
                    .filter(|&(x, y)| {
                        let [r, _, b, _] = pixel(x, y);
                        r.saturating_sub(b) > 80
                    })
                    .count()
            }
            let rest = cx.capture_screenshot(owner).unwrap();
            let state = tinted(rest.width(), |x, y| rest.get_pixel(x, y).0);
            assert!(state > 0, "the state shows at rest");
            mira_ui::hover(cx, owner, 60.0, 82.0);
            let hovered = cx.capture_screenshot(owner).unwrap();
            let state = tinted(hovered.width(), |x, y| hovered.get_pixel(x, y).0);
            assert_eq!(state, 0, "Close replaces the state on hover");
        },
    );
}

fn sized(size: f32) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, _| {
        cx.update(|cx| {
            let mut theme = cx.theme().clone();
            theme.typography = mira_ui::theme::Typography::sized(size);
            cx.set_global(theme);
        })
    }
}

#[test]
fn snapshot_long_names_scripts_and_errors() {
    for (name, size) in [
        ("stress-sessions-long", 13.0),
        ("stress-sessions-long-large-text", 16.0),
    ] {
        mira_ui::snapshot_with(
            name,
            gpui::size(px(208.0), px(320.0)),
            |_, cx| cx.new(|_| Rows(long_rows)),
            sized(size),
        );
    }
}

#[test]
fn snapshot_stress_sessions() {
    mira_ui::snapshot_with(
        "stress-sessions",
        gpui::size(px(600.0), px(320.0)),
        |_, cx| cx.new(|_| Rows(long_rows_with_shortcuts)),
        |cx, owner| {
            mira_ui::hover(cx, owner, 42.0, 80.0);
            cx.advance_clock(std::time::Duration::from_secs(1));
        },
    );
}

#[test]
fn session_hover_card_opens_beside_the_whole_row() {
    mira_ui::snapshot_with(
        "session-hover-card",
        gpui::size(px(600.0), px(150.0)),
        |_, cx| cx.new(|_| Rows(one_row)),
        |cx, owner| {
            let before = cx.capture_screenshot(owner).unwrap();
            mira_ui::hover(cx, owner, 42.0, 24.0);
            cx.advance_clock(std::time::Duration::from_secs(1));
            cx.update_window(owner, |_, window, _| window.refresh())
                .unwrap();
            cx.run_until_parked();
            let after = cx.capture_screenshot(owner).unwrap();
            let scale = before.width() / 600;
            let point = |x, y| (x * scale, y * scale);
            let (x, y) = point(260, 17);
            assert_ne!(
                before.get_pixel(x, y),
                after.get_pixel(x, y),
                "card alongside the row top"
            );
            let (x, y) = point(190, 33);
            assert_eq!(
                before.get_pixel(x, y),
                after.get_pixel(x, y),
                "row stays uncovered"
            );
            let pixel = |x, y| {
                let (x, y) = point(x, y);
                after.get_pixel(x, y)
            };
            let edge = pixel(204, 40);
            assert_eq!(
                pixel(300, 8),
                edge,
                "card edge over the stage matches its edge over the sidebar"
            );
            assert_ne!(pixel(208, 40), edge, "card edge stands out from its fill");
        },
    );
}

#[test]
fn hovered_close_button_stands_out_from_the_current_row() {
    mira_ui::snapshot_with(
        "session-close-hover",
        gpui::size(px(220.0), px(60.0)),
        |_, cx| cx.new(|_| Rows(one_row)),
        |cx, owner| {
            mira_ui::hover(cx, owner, 186.0, 30.0);
            let image = cx.capture_screenshot(owner).unwrap();
            let scale = image.width() / 220;
            let lightness = |x: u32, y: u32| image.get_pixel(x * scale, y * scale).0[0];
            let (row, button) = (lightness(150, 24), lightness(178, 24));
            assert!(
                row.abs_diff(button) >= 8,
                "hover fill {button} is too close to the row fill {row}"
            );
        },
    );
}

#[test]
fn snapshot_session_tool_menu() {
    let folder = crate::test_support::scratch("session-tool-menu");
    mira_ui::snapshot_with(
        "session-tool-menu",
        size(px(260.0), px(196.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| Rows(one_row))
        },
        |cx, owner| mira_ui::mouse_down(cx, owner, MouseButton::Right, 42.0, 16.0),
    );
}

#[test]
fn empty_client_fills_the_stage() {
    for (sidebar_open, name, size) in [
        (true, "empty-client", gpui::size(px(960.0), px(588.0))),
        (
            false,
            "empty-client-sidebar-hidden",
            gpui::size(px(920.0), px(566.0)),
        ),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot_with(
            name,
            size,
            |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, _| client.sidebar.open = sidebar_open);
                cx.new(|_| Shown(client))
            },
            |cx, window| {
                let image = cx.capture_screenshot(window).unwrap();
                let (width, height) = image.dimensions();
                let background = image.get_pixel(width * 3 / 4, height * 31 / 32);
                assert_eq!(
                    image.get_pixel(width * 3 / 4, height / 32),
                    background,
                    "the empty pane reaches the top of the window"
                );

                let scale = width as f32 / f32::from(size.width);
                let (stage_left, chrome_bottom, corner) = cx.update(|cx| {
                    let theme = cx.theme();
                    let (sidebar, corner) = if sidebar_open {
                        (theme.layout.sidebar, theme.radius.control)
                    } else {
                        (Pixels::ZERO, Pixels::ZERO)
                    };
                    (
                        (f32::from(sidebar) * scale).round() as u32,
                        (f32::from(theme.layout.chrome) * scale).round() as u32,
                        (f32::from(corner) * scale).round() as u32,
                    )
                });
                let (left, right, top, bottom) = image
                    .enumerate_pixels()
                    .filter(|&(x, y, pixel)| {
                        x >= stage_left + corner && y >= chrome_bottom && pixel != background
                    })
                    .map(|(x, y, _)| (x, x, y, y))
                    .reduce(|(left, right, top, bottom), (x, _, y, _)| {
                        (left.min(x), right.max(x), top.min(y), bottom.max(y))
                    })
                    .expect("the empty prompt is visible");
                let center_x = (left + right + 1) as f32 / 2.0;
                let center_y = (top + bottom + 1) as f32 / 2.0;
                let tolerance = 4.0 * scale;
                assert!(
                    (center_x - (stage_left + width) as f32 / 2.0).abs() <= tolerance
                        && (center_y - height as f32 / 2.0).abs() <= tolerance,
                    "the empty prompt is centered in the stage, got ({center_x}, {center_y})"
                );
            },
        );
    }
}

#[test]
fn snapshot_player_and_chrome_share_the_same_frame() {
    use crate::ruffle::{Runtime, Surface};
    let folder = crate::test_support::scratch("player-frame");
    let messages = std::cell::RefCell::new(None);
    mira_ui::snapshot_with(
        "player-frame",
        gpui::size(px(960.0), px(588.0)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            let (runtime, received) = Runtime::observed();
            messages.replace(Some(received));
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                hold_player(client, runtime, window, cx);
                client.show(window, cx);
            });
            client
        },
        |cx, window| {
            let messages = messages.take().unwrap();
            let (size, frames) = next_frame_request(&messages);
            let red = ruffle_core::Color::from_rgb(0xd41a35, 255);
            let frame = Surface::rendered(size, red);
            frames.try_send(frame).unwrap();
            cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
            cx.run_until_parked();
            let image = cx.capture_screenshot(window).unwrap();
            let (w, h) = image.dimensions();
            let player = [red.r, red.g, red.b, red.a];
            assert_eq!(image.get_pixel(w / 2, h / 2).0, player, "stage");
            assert_ne!(image.get_pixel(w / 12, h / 2).0, player, "sidebar");
            assert_ne!(image.get_pixel(w / 2, h / 32).0, player, "game bar");
            assert_sidebar_color_outside_the_corner(cx, window);
        },
    );
}

#[test]
fn snapshot_client_save_toast() {
    use crate::{
        automation::game_settings::RenderingMode,
        ruffle::{Msg, Runtime, Surface},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    let _locked = crate::data_file::block_replacement(&path);
    for (name, dimensions, count) in [
        ("client-unsaved", size(px(960.), px(588.)), 1),
        ("client-unsaved-grid", size(px(640.), px(300.)), 4),
    ] {
        let channels = std::cell::RefCell::new(Vec::new());
        mira_ui::snapshot_with(
            name,
            dimensions,
            |window, cx| {
                settings::init(path.clone(), cx);
                settings::set_confirm_close(false, cx);
                let client = Client::empty_for_tests(dir.path(), cx);
                client.update(cx, |client, cx| {
                    client.watch_notices(window, cx);
                    client.sidebar.open = count == 1;
                    if count > 1 {
                        client.layout = Layout::Grid;
                    }
                    for index in 0..count {
                        let (runtime, messages) = Runtime::observed();
                        let tab = hold_player(client, runtime, window, cx);
                        if index == 2 {
                            tab.update(cx, |view, cx| {
                                view.change_game_settings(
                                    |s| s.rendering.set(RenderingMode::Minimal),
                                    cx,
                                );
                            });
                        } else {
                            channels.borrow_mut().push(messages);
                        }
                    }
                    client.select(count - 1, window, cx);
                });
                client
            },
            |cx, window| {
                let color = ruffle_core::Color::from_rgb(0x268b87, 255);
                for messages in channels.take() {
                    let (viewport, frames) = messages
                        .try_iter()
                        .find_map(|message| match message {
                            Msg::Resize(size, Some(reply)) if !reply.is_closed() => {
                                Some((size, reply))
                            }
                            _ => None,
                        })
                        .expect("a game frame");
                    frames.try_send(Surface::rendered(viewport, color)).unwrap();
                    cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
                }
                cx.run_until_parked();
                crate::windows::dotnet::Notice::measure(cx, window);
                cx.update_window(window, |root, window, cx| {
                    let client = root.downcast::<Client>().unwrap();
                    let client = client.read(cx);
                    let active = client.sessions[client.active].view.read(cx);
                    assert!(active.pointer_ready());
                    assert_eq!(active.player_bounds.bottom(), window.viewport_size().height);
                })
                .unwrap();
            },
        );
    }
}

#[test]
fn snapshot_focusing_a_grid_tile_keeps_thin_strokes_visible() {
    use crate::ruffle::{Runtime, Surface};
    let folder = crate::test_support::scratch("grid-focus");
    let channels = std::cell::RefCell::new(Vec::new());
    mira_ui::snapshot_with(
        "grid-focus",
        size(px(960.), px(600.)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                client.layout = Layout::Grid;
                for _ in 0..8 {
                    let (runtime, messages) = Runtime::observed();
                    channels.borrow_mut().push(messages);
                    hold_player(client, runtime, window, cx);
                }
                client.select(1, window, cx);
            });
            client
        },
        |cx, window| {
            let channels = channels.take();
            let (size, frames) = next_frame_request(&channels[0]);
            let stripes = Surface::stripes(size, movie_stage(), 2);
            frames.try_send(stripes.clone()).unwrap();
            for messages in &channels[1..] {
                let (size, other) = next_frame_request(messages);
                other
                    .try_send(Surface::stripes(size, movie_stage(), 2))
                    .unwrap();
                cx.update(|cx| cx.spawn(async move |_| other.closed().await).detach());
            }
            cx.run_until_parked();
            let inactive = cx.capture_screenshot(window).unwrap();
            let tile = cx
                .update_window(window, |root, window, cx| {
                    root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                        client.select(0, window, cx);
                        client.sessions[0]
                            .view
                            .read(cx)
                            .player_bounds
                            .to_device_pixels(window.scale_factor())
                    })
                })
                .unwrap();
            cx.run_until_parked();
            assert!(!frames.is_closed(), "focus resized the game");
            frames.try_send(stripes).unwrap();
            cx.run_until_parked();
            let active = cx.capture_screenshot(window).unwrap();
            let y = u32::from(tile.center().y);
            let left = u32::from(tile.left());
            let viewport = size.fitted(Some(movie_stage()));
            assert_eq!(viewport.width(), u32::from(tile.size.width));
            assert_eq!(viewport.height(), u32::from(tile.size.height));
            for x in left..u32::from(tile.right()) {
                let white = (x - left) % 2 == 0;
                assert_eq!(
                    inactive.get_pixel(x, y)[0],
                    if white { 153 } else { 0 },
                    "inactive column {x}"
                );
                assert_eq!(
                    active.get_pixel(x, y)[0],
                    if white { 255 } else { 0 },
                    "active column {x}"
                );
            }
            cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
        },
    );
}

#[test]
fn snapshot_a_single_tile_keeps_the_same_pixels_at_both_display_scales() {
    use crate::ruffle::{Msg, Runtime, Surface};
    let folder = crate::test_support::scratch("one-tile");
    let channel = std::cell::RefCell::new(None);
    mira_ui::snapshot_with(
        "one-tile",
        size(px(960.75), px(590.75)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            let (runtime, messages) = Runtime::observed();
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                hold_player(client, runtime, window, cx);
                client.show(window, cx);
            });
            channel.replace(Some(messages));
            client
        },
        |cx, window| {
            let messages = channel.take().unwrap();
            for scale in [2., 1.] {
                cx.simulate_window_scale_factor_change(window, scale);
                cx.run_until_parked();
                let (slot, frames) = next_frame_request(&messages);
                assert_eq!(slot.scale(), f64::from(scale));
                let stripes = Surface::stripes(slot, movie_stage(), 2);
                let width = stripes.layout.viewport.width();
                assert_eq!(width, (752.75 * scale) as u32);
                frames.try_send(stripes).unwrap();
                cx.run_until_parked();
                let original = cx.capture_screenshot(window).unwrap();
                let left = (208. * scale) as u32;
                for x in 0..width {
                    assert_eq!(
                        original.get_pixel(left + x, original.height() / 2)[0],
                        if x % 2 == 0 { 255 } else { 0 },
                        "column {x} at {scale}x"
                    );
                }
                for _ in 0..2 {
                    cx.update_window(window, |root, window, cx| {
                        root.downcast::<Client>()
                            .unwrap()
                            .update(cx, |client, cx| client.toggle_grid(window, cx));
                    })
                    .unwrap();
                    cx.run_until_parked();
                    let after = cx.capture_screenshot(window).unwrap();
                    assert_eq!(original.dimensions(), after.dimensions());
                    assert!(
                        original
                            .rows()
                            .zip(after.rows())
                            .skip((40. * scale) as usize)
                            .all(|(a, b)| a.skip(left as usize).eq(b.skip(left as usize))),
                        "game pixels shifted at {scale}x"
                    );
                    assert!(!frames.is_closed());
                    assert!(
                        !messages
                            .try_iter()
                            .any(|msg| matches!(msg, Msg::Resize(..)))
                    );
                }
                cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
            }
        },
    );
}

#[test]
fn snapshot_grid_and_sidebar_keep_one_pixel_detail_through_a_cancelled_change() {
    use crate::ruffle::{Runtime, Surface};
    let folder = crate::test_support::scratch("stage-detail");
    let channel = std::cell::RefCell::new(None);
    mira_ui::snapshot_with(
        "stage-detail",
        size(px(960.), px(600.)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            let (runtime, messages) = Runtime::observed();
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                hold_player(client, runtime, window, cx);
                for _ in 1..8 {
                    hold_player(client, Runtime::observed().0, window, cx);
                }
                client.show(window, cx);
            });
            channel.replace(Some(messages));
            client
        },
        |cx, window| {
            let messages = channel.take().unwrap();
            let (slot, frames) = next_frame_request(&messages);
            let stripes = Surface::stripes(slot, movie_stage(), 3);
            let narrow = stripes.layout.viewport;
            frames.try_send(stripes).unwrap();
            cx.run_until_parked();
            let original = cx.capture_screenshot(window).unwrap();
            let (w, h) = original.dimensions();
            let left = w - narrow.width();
            for x in left..w {
                let value = if (x - left) % 3 == 0 { 255 } else { 0 };
                assert_eq!(
                    original.get_pixel(x, h / 2).0,
                    [value, value, value, 255],
                    "sidebar column {x}"
                );
            }
            cx.update_window(window, |root, window, cx| {
                root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                    client.toggle_sidebar(window, cx);
                })
            })
            .unwrap();
            cx.run_until_parked();
            let (wide, ready) = next_frame_request(&messages);
            assert!(wide.width() > slot.width());
            assert!(
                original == cx.capture_screenshot(window).unwrap(),
                "hiding the sidebar changed the old pixels before the new frame"
            );
            ready
                .try_send(Surface::stripes(wide, movie_stage(), 3))
                .unwrap();
            cx.run_until_parked();
            let full = cx.capture_screenshot(window).unwrap();
            for x in 0..w {
                let value = if x % 3 == 0 { 255 } else { 0 };
                assert_eq!(
                    full.get_pixel(x, h / 2).0,
                    [value, value, value, 255],
                    "column {x}"
                );
            }
            assert_eq!(full.get_pixel(w / 2, h - 1).0, [0, 0, 0, 255], "letterbox");
            let toggle = |cx: &mut gpui::HeadlessAppContext| {
                cx.update_window(window, |root, window, cx| {
                    root.downcast::<Client>()
                        .unwrap()
                        .update(cx, |client, cx| client.toggle_grid(window, cx))
                })
                .unwrap();
                cx.run_until_parked();
                let image = cx.capture_screenshot(window).unwrap();
                assert!(full == image, "a pending tile changed the displayed frame");
            };
            toggle(cx);
            let (tile, pending) = next_frame_request(&messages);
            assert!(tile.width() < slot.width());
            toggle(cx);
            assert!(
                pending.is_closed(),
                "a late tile must not replace the full frame"
            );
            let (again, resumed) = next_frame_request(&messages);
            assert_eq!(again, wide);
            cx.update(|cx| cx.spawn(async move |_| resumed.closed().await).detach());
        },
    );
}

struct CollapsedBar(Entity<Client>, Option<Tally>);

impl Render for CollapsedBar {
    #[expect(
        clippy::disallowed_methods,
        reason = "black stands in for the game under the bar"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tally = self.1;
        let (inset, start) = self.0.update(cx, |client, cx| {
            let inset = bar_layout(window, client.sidebar, cx.theme()).inset;
            (inset, client.bar_start(tally, window, cx))
        });
        div()
            .window_text(cx.theme())
            .relative()
            .size_full()
            .bg(gpui::black())
            .child(
                div()
                    .bg(cx.theme().background)
                    .child(crate::windows::game_bar::preview(inset, cx)),
            )
            .child(start)
    }
}

#[test]
fn an_update_settles_into_the_sidebar_once() {
    use crate::updates::UpdateState;
    let update = || UpdateState::available_preview(semver::Version::new(0, 2, 0), None);
    let client_with = |folder: std::path::PathBuf, sidebar_open: bool| {
        move |_: &mut Window, cx: &mut App| {
            crate::settings::init(folder.join("settings.json"), cx);
            cx.set_global(crate::updates::UpdateController::preview(UpdateState::Idle));
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, _| client.sidebar.open = sidebar_open);
            cx.new(|_| Shown(client))
        }
    };

    for (name, sidebar_open) in [
        ("client-update-arrives", true),
        ("client-update-dot-arrives", false),
    ] {
        let arriving = mira_ui::observe(
            gpui::size(px(720.0), px(360.0)),
            Duration::from_millis(400),
            client_with(crate::test_support::scratch(name), sidebar_open),
            |cx, _| cx.update(|cx| crate::updates::UpdateController::set(cx, update())),
        );
        let moving = arriving.frames.iter().filter(|f| f.changed > 0).count();
        assert!(moving > 3, "{name} eased in over {moving} frames");
        assert!(
            arriving.settled_at() <= mira_ui::motion::SETTLE + Duration::from_millis(17),
            "{name} settled at {:?}",
            arriving.settled_at()
        );
    }

    let revealed = mira_ui::observe(
        gpui::size(px(720.0), px(360.0)),
        Duration::from_millis(400),
        client_with(
            crate::test_support::scratch("client-update-revealed"),
            false,
        ),
        |cx, owner| {
            cx.update(|cx| crate::updates::UpdateController::set(cx, update()));
            cx.advance_clock(Duration::from_secs(1));
            cx.update_window(owner, |root, window, cx| {
                let client = root.downcast::<Shown>().unwrap().read(cx).0.clone();
                client.update(cx, |client, cx| client.toggle_sidebar(window, cx));
            })
            .unwrap();
        },
    );
    assert_eq!(
        revealed.frames.iter().filter(|f| f.changed > 0).count(),
        1,
        "showing the sidebar later shows the button at rest"
    );
}

#[gpui::test]
fn the_tab_menu_button_ends_before_the_bar_it_sits_beside(cx: &mut gpui::TestAppContext) {
    let folder = crate::test_support::scratch("client-tab-menu-room");
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(folder.join("settings.json"), cx);
    });
    let (bar, cx) =
        cx.add_window_view(|_, cx| CollapsedBar(Client::empty_for_tests(&folder, cx), None));
    cx.run_until_parked();
    let button = cx.debug_bounds("tab-menu").unwrap().right();
    let inset = cx.update(|window, cx| {
        let sidebar = bar.read(cx).0.read(cx).sidebar;
        bar_layout(window, sidebar, cx.theme()).inset
    });
    assert!(
        button <= inset,
        "the button ends at {button:?} and the bar starts at {inset:?}"
    );
}

#[test]
fn snapshot_collapsed_bar() {
    for (name, tally) in [
        ("client-collapsed-bar", None),
        ("client-collapsed-bar-finished", Some(Tally::Finished(3))),
        ("client-collapsed-bar-needs-you", Some(Tally::NeedYou(12))),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot(name, gpui::size(px(720.0), px(80.0)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            cx.new(|_| CollapsedBar(client, tally))
        });
    }
}

struct TabMenu {
    rows: fn(EntityId) -> Vec<TabRow>,
    active: usize,
}

impl Render for TabMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (rows, view, active) = (self.rows, cx.entity_id(), self.active);
        let tally = Tally::of(
            rows(view)
                .iter()
                .map(|row| (row.glance.standing, row.unseen)),
        );
        let menu = DropdownMenu::new("tab-menu")
            .trigger(tab_menu_button(tally, cx))
            .width(TAB_MENU_WIDTH)
            .default_open(true)
            .items(move |_, cx| {
                let client = WeakEntity::new_invalid();
                tab_items(&client, &rows(view), active, cx)
            });
        div()
            .window_text(&theme)
            .size_full()
            .bg(theme.background)
            .child(
                window_bar(window, cx)
                    .gap(theme.layout.space(0.5))
                    .child(bar_icon_button(
                        "sidebar-toggle",
                        Icon::Sidebar,
                        "Show sidebar",
                    ))
                    .child(with_tally_dot(menu, tally, &theme)),
            )
    }
}

#[test]
fn snapshot_tab_menu() {
    let folder = crate::test_support::scratch("client-tab-menu");
    mira_ui::snapshot_with(
        "client-tab-menu",
        gpui::size(px(480.0), px(400.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| TabMenu {
                rows: long_rows,
                active: 0,
            })
        },
        |cx, owner| mira_ui::hover(cx, owner, 160.0, 104.0),
    );
}

#[test]
fn snapshot_long_tab_menu() {
    let menu = |rows, active| TabMenu { rows, active };
    for (name, TabMenu { rows, active }) in [
        ("client-tab-menu-long", menu(every_status, 5)),
        ("client-tab-menu-one", menu(one_row, 0)),
        ("client-tab-menu-held", menu(long_rows_with_shortcuts, 1)),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot(name, gpui::size(px(480.0), px(400.0)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| TabMenu { rows, active })
        });
    }
}

struct ToolBar {
    rows: fn(EntityId) -> Vec<TabRow>,
    active: usize,
    kept: Option<usize>,
    follows: bool,
    open: bool,
}

impl Render for ToolBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut rows = (self.rows)(cx.entity_id());
        for (index, row) in rows.iter_mut().enumerate() {
            row.view = EntityId::from(index as u64 + 1);
        }
        let active = self.active;
        let target = self.kept.map_or(ToolTarget::Selected, |kept| {
            ToolTarget::Pinned(rows[kept].view)
        });
        let title = rows[self.kept.unwrap_or(active)].title.clone();
        let menu = tab_menu(title, self.follows, window, cx)
            .items(move |_, cx| tab_choices(&rows, active, target, |_, _| {}, cx.theme()))
            .default_open(self.open);
        div()
            .window_text(&theme)
            .size_full()
            .bg(theme.background)
            .child(title_bar("Environment", Some(menu), window, cx))
    }
}

#[test]
fn snapshot_tool_header() {
    let bar = |rows, active, kept: Option<usize>, open| ToolBar {
        rows,
        active,
        kept,
        follows: kept.is_none(),
        open,
    };
    let one_tab = ToolBar {
        follows: false,
        ..bar(one_row, 0, None, true)
    };
    let narrow = bar(long_rows, 1, None, true);
    for (name, width, height, bar) in [
        (
            "tool-header-following",
            560.0,
            80.0,
            bar(every_status, 6, None, false),
        ),
        (
            "tool-header-kept",
            560.0,
            80.0,
            bar(every_status, 5, Some(6), false),
        ),
        ("tool-header-one-tab", 560.0, 200.0, one_tab),
        (
            "tool-header-menu-following",
            560.0,
            400.0,
            bar(every_status, 6, None, true),
        ),
        (
            "tool-header-menu-kept",
            560.0,
            400.0,
            bar(every_status, 5, Some(6), true),
        ),
        ("tool-header-narrow", 340.0, 400.0, narrow),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot(name, gpui::size(px(width), px(height)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            cx.new(|_| ToolBar { ..bar })
        });
    }
    let folder = crate::test_support::scratch("tool-header-hover");
    mira_ui::snapshot_with(
        "tool-header-hover",
        gpui::size(px(560.0), px(80.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| bar(every_status, 6, None, false))
        },
        sidebar::hover(220.0, 19.0),
    );
}

#[test]
fn snapshot_unavailable_game_frame() {
    let folder = crate::test_support::scratch("unavailable-frame");
    mira_ui::snapshot(
        "unavailable-frame",
        size(px(700.), px(380.)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            let (runtime, _) = crate::ruffle::Runtime::observed();
            client.update(cx, |client, cx| {
                hold_player(client, runtime, window, cx);
                client.show(window, cx);
            });
            client
        },
    );
}

#[test]
fn snapshot_leaving_grid_clears_the_dividers_with_the_new_frame() {
    record_leaving_grid("leaving-grid", None, 2);
    record_leaving_grid("expanding-tile", Some(movie_stage()), 2);
}

fn record_leaving_grid(
    name: &'static str,
    stage: Option<crate::ruffle::view::StageFit>,
    change_frame: usize,
) {
    use crate::ruffle::{Runtime, Surface};
    use ruffle_core::Color;
    let folder = crate::test_support::scratch("leaving-grid");
    let (player, messages) = Runtime::observed();
    let recording = mira_ui::record(
        name,
        size(px(921.), px(569.)),
        mira_ui::FRAME * 5,
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                hold_player(client, player, window, cx);
                let others = [Color::GREEN, Color::BLUE, Color::WHITE].map(|color| {
                    let (runtime, messages) = Runtime::observed();
                    hold_player(client, runtime, window, cx);
                    (color, messages)
                });
                client.layout = Layout::Grid;
                client.show(window, cx);
                for (color, messages) in std::iter::once((Color::RED, &messages))
                    .chain(others.iter().map(|(c, m)| (*c, m)))
                {
                    let (tile, frames) = next_frame_request(messages);
                    frames
                        .try_send(Surface::render_stage(tile, stage, color))
                        .unwrap();
                    cx.spawn(async move |_, _| frames.closed().await).detach();
                }
            });
            client
        },
        |cx, owner| {
            cx.update_window(owner, |_, window, cx| {
                let client = window.root::<Client>().unwrap().unwrap();
                client.update(cx, |client, cx| client.toggle_grid(window, cx));
                let (full, frames) = next_frame_request(&messages);
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, cx| {
                        frames
                            .try_send(Surface::render_stage(
                                full,
                                stage,
                                if stage.is_some() {
                                    Color::GREEN
                                } else {
                                    Color::RED
                                },
                            ))
                            .unwrap();
                        cx.spawn(async move |_| frames.closed().await).detach();
                    });
                });
            })
            .unwrap();
        },
    );
    let change = recording.frames[change_frame]
        .bounds
        .expect("the grid disappeared");
    assert_eq!(change.size.width, px(921.));
    assert!(
        recording.frames[..change_frame]
            .iter()
            .all(|frame| frame.changed == 0)
    );
    assert_eq!(recording.settled_at(), mira_ui::FRAME * change_frame as u32);
}

struct ScrollingRows {
    scroll: ScrollHandle,
    clicks: usize,
}

impl Render for ScrollingRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows = every_status(cx.entity_id());
        let needy = [0, 1, 2, 3, 4].into();
        let face = theme.clone();
        let tabs = Tabs::new("sessions", "Tabs", rows.len(), move |index| {
            rows[index].tab(&face)
        })
        .vertical()
        .selected(6)
        .track_scroll(&self.scroll)
        .on_move(|_, _, _, _| {});
        div()
            .window_text(&theme)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.frame)
            .child(EdgePills::over(
                tabs,
                &self.scroll,
                needy,
                cx.listener(|this, _, _, cx| {
                    this.clicks += 1;
                    cx.notify();
                }),
            ))
    }
}

fn scrolled_rows(down: f32) -> impl Fn(&mut Window, &mut App) -> Entity<ScrollingRows> {
    move |_, cx| {
        let scroll = ScrollHandle::new();
        scroll.set_offset(point(px(0.0), px(-down)));
        cx.new(|_| ScrollingRows { scroll, clicks: 0 })
    }
}

#[test]
fn snapshot_pills_for_tabs_out_of_view() {
    for (name, down) in [("session-pill-below", 0.0), ("session-pill-above", 300.0)] {
        mira_ui::snapshot_with(
            name,
            gpui::size(px(208.0), px(200.0)),
            scrolled_rows(down),
            |cx, _| {
                cx.run_until_parked();
                cx.advance_clock(Duration::from_secs(1));
            },
        );
    }
}

#[gpui::test]
fn a_pill_scrolls_to_the_nearest_tab_that_needs_you_and_goes_once_none_is_hidden(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(mira_ui::init);
    let (rows, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        ScrollingRows {
            scroll: ScrollHandle::new(),
            clicks: 0,
        }
    });
    cx.simulate_resize(gpui::size(px(208.0), px(200.0)));
    rows.read_with(cx, |rows, _| {
        rows.scroll.set_offset(point(px(0.0), px(-300.0)))
    });
    let settle = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..40 {
            cx.executor().advance_clock(Duration::from_millis(16));
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    };
    settle(cx);
    let offset =
        |cx: &mut gpui::VisualTestContext| rows.read_with(cx, |rows, _| rows.scroll.offset().y);
    assert_eq!(offset(cx), px(-300.0));
    assert!(cx.debug_bounds("need-you-below").is_none());
    let above = cx
        .debug_bounds("need-you-above")
        .expect("five tabs sit above");
    cx.simulate_click(above.center(), Modifiers::none());
    settle(cx);
    let row = rows.read_with(cx, |rows, _| {
        rows.scroll.bounds_for_item(4).unwrap().center().y + rows.scroll.offset().y
    });
    assert!(
        (row - px(100.0)).abs() <= px(1.0),
        "row 4 is centered, at {row:?}"
    );
    assert_eq!(rows.read_with(cx, |rows, _| rows.clicks), 1);

    rows.update(cx, |rows, cx| {
        rows.scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    });
    settle(cx);
    assert!(cx.debug_bounds("need-you-above").is_none());
}

#[test]
fn snapshot_redacted_tabs() {
    use crate::{
        accounts::{Account, setups::SetupId},
        automation::sign_in::ConnectionStatus,
        domain::player::Identity,
        tabs::{jobs::Queue, presence::Home},
    };
    let folder = crate::test_support::scratch("client-redacted");
    let shown = std::cell::RefCell::new(None);
    mira_ui::snapshot_with(
        "client-redacted",
        gpui::size(px(960.0), px(588.0)),
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            crate::settings::set_redact(true, cx);
            crate::accounts::account_settings::init(folder.join("characters"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                for (name, username) in [("Canary Main", "canarymain"), ("Canary Alt", "canaryalt")]
                {
                    let account = Account {
                        name: name.into(),
                        username: username.into(),
                        password: "canary".into(),
                        server: Some("Artix".into()),
                    };
                    let tab = cx.new(|cx| PlayerView::detached(window, cx));
                    tab.update(cx, |tab, cx| {
                        tab.adopt(&account, Queue::default(), cx);
                        let player = Identity {
                            name: username.into(),
                            guild: Some("Canary Guild".into()),
                            level: Some(100),
                            class: None,
                        };
                        let server = Some("Artix".into());
                        tab.signed_in(ConnectionStatus::Online { server, player }, cx);
                    });
                    client.hold(tab, window, cx);
                }
                let manual = cx.new(|cx| PlayerView::detached(window, cx));
                manual.update(cx, |tab, cx| {
                    tab.signed_in(online_as("Canary Stranger"), cx);
                });
                client.hold(manual, window, cx);
                client.show(window, cx);
            });
            shown.replace(Some(client.clone()));
            client
        },
        |cx, _| {
            let client = shown.take().unwrap();
            cx.update(|cx| {
                let rows = client.read(cx).rows(cx);
                let titles: Vec<_> = rows.iter().map(|row| row.title.to_string()).collect();
                assert_eq!(titles[..2], ["Account 1", "Account 2"]);
                let manual = titles[2].strip_prefix("Account ").map(str::parse::<usize>);
                assert!(matches!(manual, Some(Ok(3 | 4))), "{titles:?}");
                assert!(
                    rows[..2]
                        .iter()
                        .all(|row| row.glance.server.as_deref() == Some("Artix"))
                );
                let setup = Home::Setup {
                    id: SetupId::numbered(7),
                    name: "Canary Setup".into(),
                };
                let options = window_options(&setup, Attention::Front, cx);
                assert_eq!(
                    options.titlebar.and_then(|bar| bar.title),
                    Some("Setup 1".into())
                );
            });
        },
    );
}

#[test]
fn snapshot_switching_tabs_changes_the_account_and_game_together() {
    use crate::ruffle::{Runtime, Surface};
    let folder = crate::test_support::scratch("switching-tabs");
    let (first, a) = Runtime::observed();
    let (second, b) = Runtime::observed();
    let recording = mira_ui::record(
        "switching-tabs",
        size(px(960.), px(590.)),
        mira_ui::FRAME * 4,
        |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.sidebar.open = true;
                hold_player(client, first, window, cx);
                hold_player(client, second, window, cx);
                client.show(window, cx);
                let (size, frames) = next_frame_request(&a);
                frames
                    .try_send(Surface::rendered(size, ruffle_core::Color::RED))
                    .unwrap();
                cx.spawn(async move |_, _| frames.closed().await).detach();
            });
            client
        },
        |cx, owner| {
            mira_ui::press_keys(cx, owner, &["cmd-2"]);
            let (size, frames) = next_frame_request(&b);
            cx.update_window(owner, |_, window, _| {
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, cx| {
                        frames
                            .try_send(Surface::rendered(size, ruffle_core::Color::GREEN))
                            .unwrap();
                        cx.spawn(async move |_| frames.closed().await).detach();
                    });
                });
            })
            .unwrap();
        },
    );
    assert_eq!(recording.frames[1].changed, 0, "{}", recording.summary());
    assert!(
        recording.frames[2].bounds.unwrap().left() < px(208.),
        "the sidebar selection must change with the game"
    );
    assert_eq!(
        recording.frames[2].image.get_pixel(1000, 500).0,
        [0, 255, 0, 255]
    );
    assert_eq!(recording.settled_at(), mira_ui::FRAME * 2);
}
