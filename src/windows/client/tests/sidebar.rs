use super::*;
use crate::settings::SidebarWidth;

const LARGE: gpui::Size<Pixels> = size(px(1280.0), px(720.0));

fn with_sidebar(cx: &mut gpui::TestAppContext) -> (Entity<Client>, &mut gpui::VisualTestContext) {
    let (client, cx) = client_window(cx);
    let folder = crate::test_support::scratch("client-sidebar");
    cx.update(|_, cx| {
        crate::settings::init(folder.join("settings.json"), cx);
        client.update(cx, |client, cx| {
            client.sidebar = Sidebar::saved(cx);
            cx.notify();
        });
    });
    cx.simulate_resize(LARGE);
    cx.run_until_parked();
    (client, cx)
}

#[gpui::test]
fn the_sidebar_redraws_when_a_finished_script_ages(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    cx.simulate_accessibility_activation();
    let now = cx.executor().now();
    opened_by_hand(&client, cx).update(cx, |tab, cx| {
        tab.script.jobs.publish_as(ScriptStatus::showing(
            "hunt.ts",
            ScriptPhase::Finished,
            Some(now),
        ));
        tab.changed(cx);
    });
    let initial = crate::test_support::screen(cx);
    assert!(initial.contains("just now"), "{initial}");
    let before = client.read_with(cx, |client, _| client.renders);
    cx.executor().advance_clock(Duration::from_secs(60));
    let later = crate::test_support::screen(cx);
    assert_eq!(client.read_with(cx, |client, _| client.renders), before + 1);
    assert!(later.contains("1m ago"), "{later}");
}

#[gpui::test]
fn the_sidebar_clock_redraws_only_when_a_time_label_changes(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    let now = cx.executor().now();
    for (phase, since) in [
        (ScriptPhase::Finished, now - Duration::from_secs(3600)),
        (ScriptPhase::Running, now),
    ] {
        opened_by_hand(&client, cx).update(cx, |tab, cx| {
            tab.script
                .jobs
                .publish_as(ScriptStatus::showing("hunt.ts", phase, Some(since)));
            tab.changed(cx);
        });
    }
    cx.run_until_parked();
    let renders = |cx: &gpui::VisualTestContext| {
        client.read_with(cx, |client, cx| {
            let player = client.sessions[client.active].view.read(cx);
            [
                client.renders,
                client.sidebar_view.read(cx).renders,
                player.game.read(cx).renders,
                player.toolbar.read(cx).renders,
            ]
        })
    };
    let initial = renders(cx);
    cx.executor().advance_clock(clock::TICK);
    cx.run_until_parked();
    assert_eq!(renders(cx), initial);
    cx.executor().advance_clock(clock::TICK);
    cx.run_until_parked();
    let [root, sidebar, game, bar] = initial;
    assert_eq!(renders(cx), [root + 1, sidebar + 1, game, bar]);
}

#[gpui::test]
fn the_sidebar_clock_runs_only_while_a_row_shows_a_time(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    let tab = opened_by_hand(&client, cx);
    let now = cx.executor().now();
    for (phase, runs) in [
        (ScriptPhase::Running, true),
        (ScriptPhase::Stopped, false),
        (ScriptPhase::Finished, true),
    ] {
        tab.update(cx, |tab, cx| {
            tab.script
                .jobs
                .publish_as(ScriptStatus::showing("hunt.ts", phase.clone(), Some(now)));
            tab.changed(cx);
        });
        cx.run_until_parked();
        let clock = client.read_with(cx, |client, _| client.clock.is_some());
        assert_eq!(clock, runs, "{phase:?}");
    }
}

fn shown(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) -> f32 {
    let width = cx.update(|window, cx| client.read(cx).sidebar.shown_width(window, cx.theme()));
    let edge = cx.debug_bounds("sidebar-edge");
    assert_eq!(edge.is_some(), width > Pixels::ZERO);
    if let Some(edge) = edge {
        assert!(edge.left() < width && width < edge.right());
    }
    width.into()
}

fn saved(cx: &mut gpui::VisualTestContext) -> (bool, f32) {
    cx.update(|_, cx| {
        let saved = Sidebar::saved(cx);
        (saved.open, saved.width.pixels().into())
    })
}

fn press(at: f32, clicks: usize, cx: &mut gpui::VisualTestContext) {
    cx.simulate_event(gpui::MouseDownEvent {
        position: point(px(at), px(300.0)),
        button: MouseButton::Left,
        click_count: clicks,
        ..Default::default()
    });
    cx.run_until_parked();
}

fn release(at: f32, cx: &mut gpui::VisualTestContext) {
    cx.simulate_mouse_up(
        point(px(at), px(300.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
}

fn drag<const N: usize>(
    client: &Entity<Client>,
    to: [f32; N],
    cx: &mut gpui::VisualTestContext,
) -> [f32; N] {
    to.map(|x| {
        cx.simulate_mouse_move(
            point(px(x), px(300.0)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.run_until_parked();
        shown(client, cx)
    })
}

#[gpui::test]
fn dragging_the_sidebar_edge_resizes_it_and_past_half_its_narrowest_hides_it(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx) = with_sidebar(cx);
    press(210.0, 1, cx);
    assert_eq!(
        drag(&client, [302.0, 900.0, 122.0, 70.0, -40.0, 252.0], cx),
        [300.0, 400.0, 176.0, 0.0, 0.0, 250.0]
    );
    assert_eq!(saved(cx), (true, 208.0), "nothing is saved until the drop");
    release(252.0, cx);
    assert_eq!(saved(cx), (true, 250.0));
    assert_eq!(drag(&client, [500.0], cx), [250.0]);
}

#[gpui::test]
fn escape_returns_the_sidebar_to_the_width_it_was_dragged_from(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    press(208.0, 1, cx);
    assert_eq!(drag(&client, [320.0, 10.0], cx), [320.0, 0.0]);
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&client, cx), 208.0);
    assert_eq!(drag(&client, [320.0], cx), [208.0]);
    release(320.0, cx);
    assert_eq!(saved(cx), (true, 208.0));
}

#[gpui::test]
fn the_sidebar_comes_back_at_the_width_it_was_hidden_from(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    press(208.0, 1, cx);
    drag(&client, [300.0], cx);
    release(300.0, cx);
    press(300.0, 1, cx);
    drag(&client, [200.0, 10.0], cx);
    release(10.0, cx);
    assert_eq!(shown(&client, cx), 0.0);
    assert_eq!(saved(cx), (false, 300.0));

    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_sidebar(window, cx)));
    cx.run_until_parked();
    assert_eq!(shown(&client, cx), 300.0);
    assert_eq!(saved(cx), (true, 300.0));
}

#[gpui::test]
fn double_clicking_the_sidebar_edge_restores_its_default_width(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    press(208.0, 1, cx);
    drag(&client, [330.0], cx);
    release(330.0, cx);
    let width =
        cx.update(|window, cx| crate::windows::game_bar::min_width(window, cx.theme()) + px(260.));
    cx.simulate_resize(size(width, px(566.0)));
    cx.run_until_parked();
    let [(_, requests)] = super::grid::mounted_grid(&client, 0, cx);
    let edge = shown(&client, cx);
    assert_eq!(edge, 260.);
    press(edge, 2, cx);
    let (slot, frames) = next_frame_request(&requests);
    release(edge, cx);
    assert_eq!(saved(cx), (true, 208.));
    // A third click without a drag must leave the pending reset alone.
    press(edge, 3, cx);
    release(edge, cx);
    frames
        .try_send(crate::ruffle::Surface::fitted(slot, Some(movie_stage())))
        .unwrap();
    cx.run_until_parked();
    cx.simulate_resize(LARGE);
    cx.run_until_parked();
    assert_eq!(shown(&client, cx), 208.0);
    assert_eq!(saved(cx), (true, 208.0));
}

#[gpui::test]
fn a_narrow_window_limits_the_sidebar_without_changing_its_saved_width(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx) = with_sidebar(cx);
    press(208.0, 1, cx);
    drag(&client, [380.0], cx);
    release(380.0, cx);
    cx.simulate_resize(size(px(920.0), px(566.0)));
    cx.run_until_parked();
    let limit = shown(&client, cx);
    assert!(limit < 380.0);
    press(limit, 1, cx);
    assert_eq!(drag(&client, [500.0], cx), [limit]);
    release(500.0, cx);
    assert_eq!(saved(cx), (true, 380.0));
    cx.simulate_resize(LARGE);
    cx.run_until_parked();
    assert_eq!(shown(&client, cx), 380.0);
}

#[gpui::test]
fn a_sidebar_drag_resizes_the_players_once_and_never_reaches_the_game(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Msg, view::ViewEvent};
    let (client, cx) = with_sidebar(cx);
    let tabs = super::grid::players::<4>(&client, Layout::Grid, 0, cx);
    let requests = tabs
        .each_ref()
        .map(|(_, messages)| next_frame_request(messages));
    let send = |index: usize| {
        let (slot, reply) = &requests[index];
        reply
            .try_send(crate::ruffle::Surface::fitted(*slot, Some(movie_stage())))
            .unwrap();
    };
    for index in 0..3 {
        send(index);
    }
    cx.run_until_parked();
    let received = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        tabs.each_ref().map(|(_, messages)| {
            messages
                .try_iter()
                .filter(|message| match message {
                    Msg::View(
                        ViewEvent::MouseDown { .. }
                        | ViewEvent::MouseMove(_)
                        | ViewEvent::MouseUp { .. },
                    ) => panic!("the drag reached the game"),
                    Msg::Resize(..) => true,
                    _ => false,
                })
                .count()
        })
    };
    let width =
        |cx: &mut gpui::VisualTestContext| tabs[0].0.read_with(cx, |view, _| view.game_size.width);
    let before = width(cx);

    press(208.0, 1, cx);
    drag(&client, [300.0], cx);
    cx.simulate_keystrokes("escape");
    drag(&client, [600.0], cx);
    release(600.0, cx);
    assert_eq!(received(cx), [0; 4]);

    press(208.0, 1, cx);
    drag(&client, [240.0, 300.0, 360.0, 700.0, 380.0], cx);
    assert!(width(cx) < before, "the tile follows the drag");
    send(3);
    cx.run_until_parked();
    assert!(
        tabs[3].0.read_with(cx, |view, _| view.picture().is_some()),
        "a drag must still show incoming frames"
    );
    assert_eq!(received(cx), [0; 4]);

    release(380.0, cx);
    assert_eq!(received(cx), [1; 4]);
    let game = tabs[0].0.read_with(cx, |view, _| view.focus.clone());
    assert!(cx.update(|window, _| game.is_focused(window)));
}

#[gpui::test]
fn a_tab_switch_finishing_during_a_drag_keeps_the_sidebar_under_the_pointer(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Msg, Surface};
    for stalled in [false, true] {
        let (client, cx) = with_sidebar(cx);
        let [(_, first), (_, second)] = super::grid::players(&client, Layout::Single, 0, cx);
        let (slot, initial) = next_frame_request(&first);
        initial.try_send(Surface::new(slot)).unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| client.update(cx, |client, cx| client.select(1, window, cx)));
        let (slot, incoming) = next_frame_request(&second);

        press(208., 1, cx);
        assert_eq!(drag(&client, [260., 300.], cx), [260., 300.]);
        if stalled {
            cx.executor().advance_clock(FRAME_TIMEOUT);
        } else {
            incoming.try_send(Surface::new(slot)).unwrap();
        }
        cx.run_until_parked();
        assert_eq!(client.read_with(cx, |client, _| client.active), 1);
        assert_eq!(shown(&client, cx), 300.);
        assert_eq!(saved(cx), (true, 208.));
        assert!(!second.try_iter().any(|msg| matches!(msg, Msg::Resize(..))));

        release(300., cx);
        assert_eq!(saved(cx), (true, 300.));
        let (resized, _) = next_frame_request(&second);
        assert_eq!(
            f64::from(resized.width()) / resized.scale(),
            f64::from(LARGE.width) - 300.
        );
        assert!(!second.try_iter().any(|msg| matches!(msg, Msg::Resize(..))));
    }
}

#[gpui::test]
fn releasing_the_sidebar_edge_before_the_next_frame_still_drops_it(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Msg;
    let (client, cx) = with_sidebar(cx);
    let [(_, game)] = super::grid::mounted_grid(&client, 0, cx);
    let at = |x| point(px(x), px(300.0));
    cx.update(|window, cx| {
        for event in [
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position: at(208.0),
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: at(300.0),
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position: at(300.0),
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            window.dispatch_event(event, cx);
        }
        assert!(client.read(cx).resizing.is_none());
    });
    assert!(
        !game
            .try_iter()
            .any(|message| matches!(message, Msg::View(_)))
    );
    cx.run_until_parked();
    assert_eq!(shown(&client, cx), 300.0);
    assert_eq!(saved(cx), (true, 300.0));
}

#[gpui::test]
fn a_window_saves_only_what_it_changed_about_the_sidebar(cx: &mut gpui::TestAppContext) {
    let (client, cx) = with_sidebar(cx);
    cx.update(|window, cx| {
        crate::settings::set_sidebar_width(SidebarWidth::new(px(300.0)), cx);
        client.update(cx, |client, cx| client.toggle_sidebar(window, cx));
    });
    assert_eq!(saved(cx), (false, 300.0));
}

#[test]
fn snapshot_sidebar_widths() {
    for (name, width) in [
        ("client-sidebar-narrowest", SidebarWidth::MIN),
        ("client-sidebar-widest", SidebarWidth::MAX),
    ] {
        let folder = crate::test_support::scratch(name);
        mira_ui::snapshot(name, size(px(920.0), px(566.0)), |window, cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                client.sidebar = Sidebar {
                    open: true,
                    width: SidebarWidth::new(width),
                };
                for _ in 0..3 {
                    hold_player(client, crate::ruffle::Runtime::observed().0, window, cx);
                }
                client.show(window, cx);
            });
            client
        });
    }
}

#[gpui::test]
fn the_sidebar_moves_the_window_by_its_top_row_only(cx: &mut gpui::TestAppContext) {
    use crate::windows::window_drag::starts_at;
    let (_, cx) = with_sidebar(cx);
    assert!(starts_at(point(px(120.0), px(10.0)), cx));
    assert!(!starts_at(point(px(120.0), px(600.0)), cx));
}
