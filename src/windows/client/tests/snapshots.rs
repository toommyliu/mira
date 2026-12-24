use super::*;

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
                client.dotnet = Notice::watch(window, cx, |client| &mut client.dotnet);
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
    for path in mira_ui::snapshot(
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
    ) {
        assert!(path.exists(), "{} was not written", path.display());
    }
}

#[test]
fn snapshot_close_running_scripts() {
    for (name, window) in [
        ("client-close-running-tab", false),
        ("client-close-window", true),
    ] {
        let folder = crate::test_support::scratch(name);
        for path in mira_ui::snapshot(name, gpui::size(px(920.0), px(568.0)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.closing = Some(if window {
                    Closing::window(12)
                } else {
                    Closing {
                        open: true,
                        target: CloseTarget::Tab {
                            view: cx.entity_id(),
                            title: "Close Player1?".into(),
                        },
                    }
                });
            });
            cx.new(|_| Shown(client))
        }) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }
}

#[test]
fn snapshot_replace_running_script() {
    let folder = std::env::temp_dir().join("mira-replace-script-snapshot");
    std::fs::create_dir_all(&folder).unwrap();
    for path in mira_ui::snapshot(
        "client-replace-running-script",
        gpui::size(px(720.0), px(420.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.replacing = Some(Replacing {
                    open: true,
                    view: cx.entity_id(),
                    running: Some("hunt.ts".into()),
                    queue: true,
                });
            });
            cx.new(|_| Shown(client))
        },
    ) {
        assert!(path.exists(), "{} was not written", path.display());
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
        for path in mira_ui::snapshot(
            &format!("client-update-{state}"),
            gpui::size(px(720.0), px(360.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                cx.set_global(crate::updates::UpdateController::preview(update(state)));
                let client = Client::empty_for_tests(&folder, cx);
                if state != "collapsed" {
                    client.update(cx, |client, _| client.sidebar = Sidebar::Full);
                }
                cx.new(|_| Shown(client))
            },
        ) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }
}

#[test]
fn snapshot_sidebar_update_card() {
    use crate::updates::UpdateState;
    let folder = crate::test_support::scratch("client-update-card");
    for path in mira_ui::snapshot_with(
        "client-update-card",
        gpui::size(px(720.0), px(360.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            cx.set_global(crate::updates::UpdateController::preview(
                UpdateState::available_preview(semver::Version::new(0, 2, 0), None),
            ));
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, _| client.sidebar = Sidebar::Full);
            cx.new(|_| Shown(client))
        },
        |cx, owner| {
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: gpui::point(px(188.0 + nudge), px(340.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
            cx.advance_clock(std::time::Duration::from_secs(1));
        },
    ) {
        assert!(path.exists(), "{} was not written", path.display());
    }
}

fn glance(
    status: MemberStatus,
    state: &'static str,
    about: Option<&'static str>,
    time: Option<&'static str>,
) -> Glance {
    Glance {
        status,
        about: about.map(Into::into),
        time: time.map(Into::into),
        ..Glance::quiet(state)
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "black stands in for the game beside the sidebar"
)]
fn rows_in_a_sidebar(
    theme: &Theme,
    rows: Vec<TabPresentation>,
    current: usize,
) -> impl IntoElement + use<> {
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
                        let tab = row.tab(&face, index == current).context_menu(move |_, _| {
                            tool_menu(&WeakEntity::new_invalid(), view, &title)
                        });
                        if row.hint.is_some() {
                            return tab;
                        }
                        tab.on_close(|_, _| {})
                    })
                    .vertical()
                    .selected(current)
                    .on_reorder(|_, _, _, _| {}),
                ),
        )
}

struct SessionRow;

impl Render for SessionRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let row = TabPresentation {
            view: cx.entity_id(),
            number: 1,
            title: "Artix".into(),
            glance: Glance {
                server: Some("Twig".into()),
                script: Some("~/Mira/scripts/daily.ts".into()),
                activity: Some("18/50 Bone Dust".into()),
                ..glance(
                    MemberStatus::Running,
                    "Running",
                    Some("daily.ts"),
                    Some("14m"),
                )
            },
            unseen: false,
            hint: None,
        };
        rows_in_a_sidebar(&theme, vec![row], 0)
    }
}

struct StressRows;

impl Render for StressRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let view = cx.entity_id();
        let script = "legion-revenant-fealty-and-exalted-crown-farm.ts";
        let rows = [
            ("The Legendary Hero Of Battleon And Beyond", glance(MemberStatus::Running, "Running", Some(script), Some("11h 59m")), Some("⌘1".into())),
            ("xXx_SuperLongUsernameWithoutAnySpaces_xXx", glance(MemberStatus::NeedsYou, "Needs input", Some(script), None), Some("⌘2".into())),
            ("a", glance(MemberStatus::Failed, "Failed", Some("Couldn't join house-12345678, the room is full"), Some("59m ago")), None),
            ("Wwwwwwwwwwwwwwwwwwwwwwwwwwwwww", glance(MemberStatus::Starting, "Logging in 2/3", None, None), Some("⌘10".into())),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (title, glance, hint))| TabPresentation {
            view,
            number: index + 1,
            title: title.into(),
            glance: Glance {
                note: Some("legion-revenant-fealty-and-exalted-crown-farm.ts is waiting for you".into()),
                server: Some("Swordhaven (EU)".into()),
                script: Some("~/Mira/scripts/legion/daily-quests-and-weekly-bosses/legion-revenant-fealty-and-exalted-crown-farm.ts".into()),
                queued: 12,
                error: Some("Couldn't join house-12345678, the room is full and the fallback room house-12345679 is full too".into()),
                ..glance
            },
            unseen: false,
            hint,
        })
        .collect();
        rows_in_a_sidebar(&theme, rows, 0)
    }
}

struct StatusRows;

impl Render for StatusRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let view = cx.entity_id();
        let rows = [
            (
                "Artix",
                glance(
                    MemberStatus::Running,
                    "Running",
                    Some("daily.ts"),
                    Some("14m"),
                ),
                false,
            ),
            (
                "Alina",
                glance(
                    MemberStatus::Running,
                    "Running",
                    Some("legion-revenant.ts"),
                    Some("2h 5m"),
                ),
                false,
            ),
            (
                "Cysero",
                glance(
                    MemberStatus::NeedsYou,
                    "Needs input",
                    Some("daily.ts"),
                    None,
                ),
                false,
            ),
            (
                "Beleen",
                glance(MemberStatus::NeedsYou, "Disconnected", None, None),
                false,
            ),
            (
                "Nythera",
                glance(
                    MemberStatus::Failed,
                    "Failed",
                    Some("Bank is full"),
                    Some("3m ago"),
                ),
                false,
            ),
            (
                "Zhoom",
                glance(
                    MemberStatus::Done,
                    "Done",
                    Some("daily.ts"),
                    Some("20m ago"),
                ),
                true,
            ),
            (
                "Warlic",
                glance(MemberStatus::Done, "Done", Some("daily.ts"), Some("1h ago")),
                false,
            ),
            (
                "Galanoth",
                glance(MemberStatus::Starting, "Reconnecting", None, None),
                false,
            ),
            (
                "Rolith",
                glance(
                    MemberStatus::Idle,
                    "Stopped",
                    Some("warlord.ts"),
                    Some("2m ago"),
                ),
                false,
            ),
            (
                "Twilly",
                glance(MemberStatus::Idle, "Online", None, None),
                false,
            ),
            (
                "Robina",
                glance(
                    MemberStatus::NeedsYou,
                    "Disconnected",
                    Some("Waiting to restart daily.ts"),
                    None,
                ),
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (title, glance, unseen))| TabPresentation {
            view,
            number: index + 1,
            title: title.into(),
            glance: Glance {
                server: Some(if index % 2 == 0 { "Twig" } else { "Yorumi" }.into()),
                queued: [2, 1].get(index).copied().unwrap_or(0),
                activity: [
                    "18/50 Bone Dust",
                    "2,146/10,000 Dark Spirit Orbs for the Blinding Light of Destiny",
                ]
                .get(index)
                .map(|msg| (*msg).into()),
                ..glance
            },
            unseen,
            hint: None,
        })
        .collect();
        rows_in_a_sidebar(&theme, rows, 0)
    }
}

#[test]
fn snapshot_session_statuses() {
    for path in mira_ui::snapshot(
        "session-statuses",
        gpui::size(px(208.0), px(676.0)),
        |_, cx| cx.new(|_| StatusRows),
    ) {
        assert!(path.exists(), "{} was not written", path.display());
    }
}

#[test]
fn a_row_shows_its_state_until_hover_swaps_it_for_close() {
    mira_ui::snapshot_with(
        "session-statuses-hover",
        gpui::size(px(208.0), px(350.0)),
        |_, cx| cx.new(|_| StatusRows),
        |cx, owner| {
            fn tinted(width: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> usize {
                let scale = width / 208;
                (100 * scale..200 * scale)
                    .flat_map(|x| (155 * scale..178 * scale).map(move |y| (x, y)))
                    .filter(|&(x, y)| {
                        let [r, _, b, _] = pixel(x, y);
                        r.saturating_sub(b) > 80
                    })
                    .count()
            }
            let rest = cx.capture_screenshot(owner).unwrap();
            let state = tinted(rest.width(), |x, y| rest.get_pixel(x, y).0);
            assert!(state > 0, "the state shows at rest");
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: point(px(60.0 + nudge), px(167.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
            let hovered = cx.capture_screenshot(owner).unwrap();
            let state = tinted(hovered.width(), |x, y| hovered.get_pixel(x, y).0);
            assert_eq!(state, 0, "Close replaces the state on hover");
        },
    );
}

#[test]
fn snapshot_stress_sessions() {
    mira_ui::snapshot_with(
        "stress-sessions",
        gpui::size(px(600.0), px(320.0)),
        |_, cx| cx.new(|_| StressRows),
        |cx, owner| {
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: point(px(42.0 + nudge), px(80.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
            cx.advance_clock(std::time::Duration::from_secs(1));
        },
    );
}

#[test]
fn session_hover_card_opens_beside_the_whole_row() {
    mira_ui::snapshot_with(
        "session-hover-card",
        gpui::size(px(600.0), px(150.0)),
        |_, cx| cx.new(|_| SessionRow),
        |cx, owner| {
            let before = cx.capture_screenshot(owner).unwrap();
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: point(px(42.0 + nudge), px(24.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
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
        |_, cx| cx.new(|_| SessionRow),
        |cx, owner| {
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: point(px(186.0 + nudge), px(30.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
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
    mira_ui::snapshot_with(
        "session-tool-menu",
        size(px(260.0), px(196.0)),
        |_, cx| cx.new(|_| SessionRow),
        |cx, owner| {
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Right,
                        position: point(px(42.0), px(16.0)),
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .unwrap();
            cx.run_until_parked();
        },
    );
}

#[test]
fn empty_client_fills_the_stage() {
    for (sidebar, name, size) in [
        (
            Sidebar::Full,
            "empty-client",
            gpui::size(px(960.0), px(588.0)),
        ),
        (
            Sidebar::Hidden,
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
                client.update(cx, |client, _| client.sidebar = sidebar);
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
                let (stage_left, chrome_bottom) = cx.update(|cx| {
                    let theme = cx.theme();
                    (
                        (f32::from(sidebar.width(theme)) * scale).round() as u32,
                        (f32::from(theme.layout.chrome) * scale).round() as u32,
                    )
                });
                let (left, right, top, bottom) = image
                    .enumerate_pixels()
                    .filter(|&(x, y, pixel)| {
                        x >= stage_left && y >= chrome_bottom && pixel != background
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
                client.sidebar = Sidebar::Full;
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
        },
    );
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
                client.sidebar = Sidebar::Full;
                client.layout = Layout::Grid;
                for _ in 0..8 {
                    let (runtime, messages) = Runtime::observed();
                    channels.borrow_mut().push(messages);
                    let tab = hold_player(client, runtime, window, cx);
                    tab.update(cx, |view, _| view.stage = Some(movie_stage()));
                }
                client.select(1, window, cx);
            });
            client
        },
        |cx, window| {
            let channels = channels.take();
            let (size, frames) = next_frame_request(&channels[0]);
            let stripes = Surface::stripes(size, 2);
            frames.try_send(stripes.clone()).unwrap();
            for messages in &channels[1..] {
                let (size, other) = next_frame_request(messages);
                other.try_send(Surface::stripes(size, 2)).unwrap();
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
            assert_eq!(size.width(), u32::from(tile.size.width));
            assert_eq!(size.height(), u32::from(tile.size.height));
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
fn snapshot_grid_and_sidebar_restore_one_pixel_detail_without_a_new_game_frame() {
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
                client.sidebar = Sidebar::Full;
                let active = hold_player(client, runtime, window, cx);
                active.update(cx, |view, _| view.stage = Some(movie_stage()));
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
            let (viewport, frames) = next_frame_request(&messages);
            frames.try_send(Surface::stripes(viewport, 3)).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |root, window, cx| {
                root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                    client.toggle_sidebar(window, cx);
                    assert!(!frames.is_closed(), "sidebar resized the single game");
                    client.toggle_grid(window, cx);
                })
            })
            .unwrap();
            cx.run_until_parked();
            let grid = cx.capture_screenshot(window).unwrap();
            let (_, pending) = next_frame_request(&messages);
            // Until the tile arrives, each pixel covers about three source columns.
            for x in 0..grid.width() / 3 - viewport.scale() as u32 {
                let value = grid.get_pixel(x, grid.height() / 5)[0];
                assert!(value.abs_diff(85) <= 2, "column {x} changed to {value}");
            }
            cx.update_window(window, |root, window, cx| {
                root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                    client.toggle_grid(window, cx);
                })
            })
            .unwrap();
            cx.run_until_parked();
            assert!(
                pending.is_closed(),
                "the late tile must not replace the full frame"
            );
            let (_, resumed) = next_frame_request(&messages);
            let image = cx.capture_screenshot(window).unwrap();
            let (w, h) = image.dimensions();
            assert_eq!(viewport.width(), w);
            for x in 0..w {
                let value = if x % 3 == 0 { 255 } else { 0 };
                assert_eq!(
                    image.get_pixel(x, h / 2).0,
                    [value, value, value, 255],
                    "column {x}"
                );
            }
            assert_eq!(image.get_pixel(w / 2, h - 1).0, [0, 0, 0, 255], "letterbox");
            cx.update(|cx| cx.spawn(async move |_| resumed.closed().await).detach());
        },
    );
}

struct CollapsedBar(Entity<Client>, Option<Unsettled>);

impl Render for CollapsedBar {
    #[expect(
        clippy::disallowed_methods,
        reason = "black stands in for the game under the bar"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unsettled = self.1;
        let (inset, start) = self.0.update(cx, |client, cx| {
            let inset = bar_layout(window, client.sidebar, cx.theme()).inset;
            (inset, client.bar_start(unsettled, window, cx))
        });
        div()
            .window_text(cx.theme())
            .relative()
            .size_full()
            .bg(gpui::black())
            .child(crate::windows::game_bar::preview(inset, cx))
            .child(start)
    }
}

#[test]
fn an_update_settles_into_the_sidebar_once() {
    use crate::updates::UpdateState;
    let update = || UpdateState::available_preview(semver::Version::new(0, 2, 0), None);
    let client_with = |folder: std::path::PathBuf, sidebar: Sidebar| {
        move |_: &mut Window, cx: &mut App| {
            crate::settings::init(folder.join("settings.json"), cx);
            cx.set_global(crate::updates::UpdateController::preview(UpdateState::Idle));
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, _| client.sidebar = sidebar);
            cx.new(|_| Shown(client))
        }
    };

    for (name, sidebar) in [
        ("client-update-arrives", Sidebar::Full),
        ("client-update-dot-arrives", Sidebar::Hidden),
    ] {
        let arriving = mira_ui::record(
            name,
            gpui::size(px(720.0), px(360.0)),
            Duration::from_millis(400),
            client_with(crate::test_support::scratch(name), sidebar),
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

    let revealed = mira_ui::record(
        "client-update-revealed",
        gpui::size(px(720.0), px(360.0)),
        Duration::from_millis(400),
        client_with(
            crate::test_support::scratch("client-update-revealed"),
            Sidebar::Hidden,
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

#[test]
fn snapshot_collapsed_bar() {
    let needs_you = Unsettled {
        worst: Notice::NeedsYou,
        tabs: 2,
    };
    for (name, unsettled) in [
        ("client-collapsed-bar", None),
        ("client-collapsed-bar-needs-you", Some(needs_you)),
    ] {
        let folder = crate::test_support::scratch(name);
        for path in mira_ui::snapshot(name, gpui::size(px(720.0), px(80.0)), move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            cx.new(|_| CollapsedBar(client, unsettled))
        }) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }
}

struct TabMenu {
    extra: usize,
    active: usize,
}

impl Render for TabMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let menu = DropdownMenu::new("tab-menu")
            .trigger(bar_icon_button(
                "tab-menu",
                Icon::GalleryVerticalEnd,
                "Tabs",
            ))
            .width(TAB_MENU_WIDTH)
            .default_open(true)
            .items({
                let (extra, active) = (self.extra, self.active);
                move |_, cx| {
                    let tab = |title: &str, glance: &str, number: usize| MenuTab {
                        title: title.to_owned().into(),
                        glance: glance.to_owned().into(),
                        active: number == active,
                        shortcut: keys_for(&SelectSession(number - 1), cx),
                    };
                    let mut tabs = vec![
                        tab("Artix", "Running · hunt.ts · 18/50 Bone Dust", 1),
                        tab("Zorbak", "Logging in 2/3", 2),
                        tab("Warlic", "Twig", 3),
                    ];
                    tabs.extend((4..4 + extra).map(|number| {
                        tab(
                            &format!("Farmer{number}"),
                            "Running · daily.ts · 2h 5m",
                            number,
                        )
                    }));
                    tab_items(&WeakEntity::new_invalid(), tabs, Layout::Single, cx)
                }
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
                    .child(menu),
            )
    }
}

#[test]
fn snapshot_tab_menu() {
    let folder = crate::test_support::scratch("client-tab-menu");
    mira_ui::snapshot_with(
        "client-tab-menu",
        gpui::size(px(480.0), px(260.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| TabMenu {
                extra: 0,
                active: 1,
            })
        },
        |cx, owner| {
            for nudge in [0.0, 1.0] {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            position: point(px(160.0 + nudge), px(104.0)),
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.refresh();
                })
                .unwrap();
                cx.run_until_parked();
            }
        },
    );
}

#[test]
fn snapshot_long_tab_menu() {
    let folder = crate::test_support::scratch("client-tab-menu-long");
    for path in mira_ui::snapshot(
        "client-tab-menu-long",
        gpui::size(px(480.0), px(400.0)),
        move |_, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            bind_keys(cx);
            crate::windows::shortcuts::apply(cx);
            cx.new(|_| TabMenu {
                extra: 9,
                active: 11,
            })
        },
    ) {
        assert!(path.exists(), "{} was not written", path.display());
    }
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
    record_leaving_grid("leaving-grid", None, 1);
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
                let active = hold_player(client, player, window, cx);
                active.update(cx, |view, _| view.stage = stage);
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
                    frames.try_send(Surface::rendered(tile, color)).unwrap();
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
                            .try_send(Surface::rendered(
                                full,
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
