use super::*;

#[gpui::test]
fn dismissing_a_save_toast_restores_clicks_without_resizing_the_game(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Msg, Runtime, Surface, view::ViewEvent};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let client = cx.update(|cx| {
        mira_ui::init(cx);
        cx.set_reduce_motion(true);
        settings::init(path.clone(), cx);
        Client::empty_for_tests(dir.path(), cx)
    });
    let (_, cx) = cx.add_window_view(|_, _| Shown(client.clone()));
    cx.simulate_resize(size(px(640.), px(300.)));
    let (runtime, messages) = Runtime::observed();
    let active = cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.watch_notices(window, cx);
            let active = hold_player(client, runtime, window, cx);
            client.show(window, cx);
            active
        })
    });
    cx.run_until_parked();
    let (full, frames) = next_frame_request(&messages);
    frames.try_send(Surface::new(full)).unwrap();
    cx.run_until_parked();
    let bounds = active.read_with(cx, |tab, _| tab.player_bounds);
    let locked = crate::data_file::block_replacement(&path);
    cx.update(|_, cx| settings::set_confirm_close(false, cx));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let toast = "toast: Couldn't save settings";
    let card = cx.debug_bounds(toast).unwrap();
    assert!(card.left() > bounds.left());
    assert!(card.bottom() < bounds.bottom(), "{card:?} in {bounds:?}");
    assert!(cx.debug_bounds("retry-settings").is_none());
    assert_eq!(active.read_with(cx, |tab, _| tab.player_bounds), bounds);
    assert!(
        !messages
            .try_iter()
            .any(|msg| matches!(msg, Msg::Resize(..)))
    );

    cx.simulate_keystrokes("f6 escape");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds(toast).is_none());
    cx.simulate_click(card.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        messages
            .try_iter()
            .any(|msg| matches!(msg, Msg::View(ViewEvent::MouseDown { .. })))
    );
    drop(locked);
    cx.update(|_, cx| settings::retry(cx));
    cx.run_until_parked();
    let locked = crate::data_file::block_replacement(&path);
    cx.update(|_, cx| settings::set_confirm_close(true, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds(toast).is_some());
    let try_again = |cx: &mut gpui::VisualTestContext| {
        crate::test_support::press(cx, "f6 tab enter");
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    try_again(cx);
    assert!(cx.debug_bounds(toast).is_some());
    drop(locked);
    try_again(cx);
    assert!(cx.debug_bounds(toast).is_none());
    assert!(
        !settings::Settings::load(&path)
            .unwrap()
            .skip_close_confirmation
    );
}

#[gpui::test]
fn dismissing_a_save_error_keeps_the_download_toast(cx: &mut gpui::TestAppContext) {
    use crate::{packages::dotnet::RuntimeState, windows::dotnet::test_runtime};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    let _locked = crate::data_file::block_replacement(&path);
    let progress = cx.update(|cx| {
        mira_ui::init(cx);
        cx.set_reduce_motion(true);
        settings::init(path.clone(), cx);
        test_runtime(
            RuntimeState::Downloading {
                received: 1,
                total: 3,
            },
            cx,
        )
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let client = Client::empty_for_tests(dir.path(), cx);
        client.update(cx, |client, cx| client.watch_notices(window, cx));
        Shown(client)
    });
    cx.run_until_parked();
    cx.update(|_, cx| settings::set_confirm_close(false, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("f6");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let download = "toast: Downloading .NET for C# scripts";
    let save = "toast: Couldn't save settings";
    assert!(cx.debug_bounds(download).unwrap().bottom() < cx.debug_bounds(save).unwrap().top());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds(save).is_none());
    assert!(cx.debug_bounds(download).is_some());
    progress.send_replace(RuntimeState::Ready);
    cx.run_until_parked();
    assert!(cx.debug_bounds(download).is_none());
    assert!(cx.debug_bounds(save).is_none());
}

#[gpui::test]
fn a_stalled_tile_can_only_delay_the_grid_until_the_deadline(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, messages), (slow, neighbor)] = players(&client, Layout::Single, 0, cx);
    let (full, old) = next_frame_request(&messages);
    old.try_send(Surface::new(full)).unwrap();
    cx.run_until_parked();
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    cx.run_until_parked();
    let (left, frames) = next_frame_request(&messages);
    let (right, delayed) = next_frame_request(&neighbor);
    assert!(old.is_closed());
    assert!(active.read_with(cx, |view, _| view.picture().is_some()
        && !view.pointer_ready()));
    frames.try_send(Surface::new(left)).unwrap();
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Single));
    assert_eq!(
        active.read_with(cx, |view, _| view.picture().unwrap().layout.slot),
        full
    );
    cx.executor().advance_clock(FRAME_TIMEOUT);
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));
    assert!(!slow.read_with(cx, |view, _| view.pointer_ready()));
    delayed.try_send(Surface::new(right)).unwrap();
    cx.run_until_parked();
    assert!(slow.read_with(cx, |view, _| view.pointer_ready()));
}

#[gpui::test]
fn a_closed_frame_stream_can_be_retried_without_restarting_the_player(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, messages)] = players(&client, Layout::Single, 0, cx);
    let (original, reply) = next_frame_request(&messages);
    drop(reply);
    cx.run_until_parked();
    let retry = cx
        .debug_bounds("retry-display")
        .expect("retry control")
        .center();
    cx.simulate_click(retry, Modifiers::none());
    cx.run_until_parked();
    let (again, reply) = next_frame_request(&messages);
    assert_eq!(again, original);
    assert!(reply.try_send(Surface::new(again)).is_ok());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));
    assert!(cx.debug_bounds("retry-display").is_none());
}

type ObservedPlayer = (
    Entity<PlayerView>,
    std::sync::mpsc::Receiver<crate::ruffle::Msg>,
);

pub(super) fn players<const N: usize>(
    client: &Entity<Client>,
    layout: Layout,
    selected: usize,
    cx: &mut gpui::VisualTestContext,
) -> [ObservedPlayer; N] {
    let tabs = cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            let tabs = std::array::from_fn(|_| {
                let (runtime, messages) = crate::ruffle::Runtime::observed();
                (hold_player(client, runtime, window, cx), messages)
            });
            client.layout = layout;
            client.select(selected, window, cx);
            tabs
        })
    });
    cx.run_until_parked();
    tabs
}

pub(super) fn mounted_grid<const N: usize>(
    client: &Entity<Client>,
    selected: usize,
    cx: &mut gpui::VisualTestContext,
) -> [ObservedPlayer; N] {
    use crate::ruffle::Surface;
    let tabs = players(client, Layout::Grid, selected, cx);
    for (_, messages) in &tabs {
        let (tile, reply) = next_frame_request(messages);
        reply
            .try_send(Surface::fitted(tile, Some(movie_stage())))
            .unwrap();
        cx.spawn(async move |_| reply.closed().await).detach();
    }
    cx.run_until_parked();
    tabs
}

#[gpui::test]
fn a_game_frame_redraws_only_its_tile(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;

    let (client, cx) = client_window(cx);
    client.update(cx, |client, _| client.sidebar.open = true);
    cx.simulate_resize(size(px(1280.), px(720.)));
    let tabs = players::<7>(&client, Layout::Grid, 0, cx);
    let frames: Vec<_> = tabs
        .iter()
        .map(|(_, messages)| next_frame_request(messages))
        .collect();
    let mut pictures: Vec<_> = frames
        .iter()
        .map(|(slot, send)| {
            let picture = Surface::new(*slot);
            send.try_send(picture.clone()).unwrap();
            picture
        })
        .collect();
    cx.run_until_parked();
    let counts = |cx: &gpui::VisualTestContext| {
        client.read_with(cx, |client, cx| {
            assert!(client.sidebar.open);
            let active = tabs[0].0.read(cx);
            [
                active.game.read(cx).renders,
                tabs[1..]
                    .iter()
                    .map(|(view, _)| view.read(cx).game.read(cx).renders)
                    .sum(),
                active.toolbar.read(cx).renders,
                client.sidebar_view.read(cx).renders,
            ]
        })
    };
    let before = counts(cx);
    assert!(before.iter().all(|n| *n > 0));
    let (slot, send) = &frames[0];
    for _ in 0..10 {
        pictures[0] = Surface::new(*slot);
        send.try_send(pictures[0].clone()).unwrap();
        cx.run_until_parked();
        cx.update(|window, _| {
            let surfaces = &window.rendered_scene().surfaces;
            assert_eq!(surfaces.len(), tabs.len());
            for picture in &pictures {
                assert!(
                    surfaces
                        .iter()
                        .any(|surface| std::ptr::eq(&*surface.image_buffer, &*picture.image))
                );
            }
        });
    }
    let after = counts(cx);
    assert_eq!(std::array::from_fn(|i| after[i] - before[i]), [10, 0, 0, 0]);

    let automation = tabs[0].0.read_with(cx, |view, _| view.automation.clone());
    automation.update_auto_relogin(|s| s.enabled = true);
    cx.run_until_parked();
    let toggled = counts(cx);
    assert_eq!(std::array::from_fn(|i| toggled[i] - after[i]), [0, 0, 1, 0]);

    // The selected player is a shared dependency of three sibling views.
    tabs[0].0.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let changed = counts(cx);
    assert_eq!(
        std::array::from_fn(|i| changed[i] - toggled[i]),
        [1, 0, 1, 1]
    );
}

#[gpui::test]
fn unchanged_toolbar_buttons_remain_accessible_across_game_frames(cx: &mut gpui::TestAppContext) {
    use crate::{ruffle::Surface, test_support::accessibility_tree};
    use gpui::accesskit::{Action, ActionRequest, NodeId, TreeId};

    let (client, cx) = client_window(cx);
    let [(_, messages)] = players(&client, Layout::Grid, 0, cx);
    let (slot, frames) = next_frame_request(&messages);
    frames.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    cx.simulate_accessibility_activation();

    let buttons = |cx: &mut gpui::VisualTestContext| {
        let tree = accessibility_tree(cx);
        let nodes = tree["nodes"].as_object().unwrap();
        ["Windows", "Options"].map(|label| {
            let button = nodes
                .values()
                .find(|node| node["aria"]["role"] == "Button" && node["aria"]["label"] == label)
                .unwrap_or_else(|| panic!("missing {label} button"));
            NodeId(button["accesskit_id"].as_str().unwrap().parse().unwrap())
        })
    };
    let [windows, options] = buttons(cx);

    let next = Surface::new(slot);
    frames.try_send(next.clone()).unwrap();
    cx.run_until_parked();
    cx.update(|window, _| {
        let surfaces = &window.rendered_scene().surfaces;
        assert_eq!(surfaces.len(), 1);
        assert!(std::ptr::eq(&*surfaces[0].image_buffer, &*next.image));
    });
    assert_eq!(buttons(cx), [windows, options]);

    assert!(cx.debug_bounds("options-form").is_none());
    cx.update(|window, cx| {
        window.simulate_a11y_action(
            ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: options,
                data: None,
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_some());
}

#[gpui::test]
fn cached_toolbar_tracks_servers_only_during_an_open_relogin_menu(cx: &mut gpui::TestAppContext) {
    use crate::windows::game_bar::ToggleOptionsMenu;
    let (client, cx) = client_window(cx);
    let [(tab, _messages)] = mounted_grid(&client, 0, cx);
    let servers = tab.update(cx, |view, cx| {
        view.login_captured = true;
        cx.notify();
        view.servers.clone()
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.focus(&tab.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    let counts = |cx: &gpui::VisualTestContext| {
        tab.read_with(cx, |view, cx| {
            (view.game.read(cx).renders, view.toolbar.read(cx).renders)
        })
    };
    let (game, bar) = counts(cx);
    servers.write(cx, vec!["Twig".into()]);
    cx.run_until_parked();
    assert_eq!(counts(cx), (game, bar + 1));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let closed = counts(cx);
    servers.write(cx, vec!["Artix".into()]);
    cx.run_until_parked();
    assert_eq!(counts(cx), closed);
}

#[gpui::test]
fn collapsed_tab_menu_follows_background_tabs_but_ignores_game_frames(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    client.update(cx, |client, _| client.sidebar.open = false);
    let [(_, messages), (background, _)] = players(&client, Layout::Single, 0, cx);
    let (slot, frames) = next_frame_request(&messages);
    let renders = |cx: &gpui::VisualTestContext| {
        client.read_with(cx, |client, cx| client.tab_controls.read(cx).renders)
    };
    let before = renders(cx);
    assert!(before > 0);
    for _ in 0..10 {
        frames.try_send(Surface::new(slot)).unwrap();
        cx.run_until_parked();
    }
    assert_eq!(renders(cx), before);
    background.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(renders(cx), before + 1);
}

#[gpui::test]
fn repeated_grid_toggles_do_not_wait_for_a_busy_game(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{Msg, Surface};
    let (client, cx) = client_window(cx);
    let tabs = mounted_grid::<8>(&client, 0, cx);
    let mut missed = vec![];
    for press in 1..=14 {
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
        cx.run_until_parked();
        for (_, messages) in &tabs[..7] {
            for msg in messages.try_iter() {
                if let Msg::Resize(size, Some(reply)) = msg {
                    reply.try_send(Surface::new(size)).unwrap();
                    cx.spawn(async move |_| reply.closed().await).detach();
                }
            }
        }
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(83));
        cx.run_until_parked();
        if client.read_with(cx, |client, _| client.layout == Layout::Grid) != (press % 2 == 0) {
            missed.push(press);
        }
    }
    assert!(missed.is_empty(), "missed presses {missed:?}");
}

#[gpui::test]
fn a_grid_expansion_can_be_cancelled_or_outlive_a_stalled_player(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{Runtime, Surface};
    let (client, cx) = client_window(cx);
    let (player, messages) = Runtime::observed();
    let active = cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            let active = hold_player(client, player, window, cx);
            hold_player(client, Runtime::observed().0, window, cx);
            client.set_layout(Layout::Grid, window, cx);
            active
        })
    });
    let toggle = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
        cx.run_until_parked();
    };
    let (tile, first) = next_frame_request(&messages);
    first.try_send(Surface::new(tile)).unwrap();
    cx.run_until_parked();
    toggle(cx);
    let (full, stale) = next_frame_request(&messages);
    assert!(full.width() > tile.width());
    toggle(cx);
    let (small, resumed) = next_frame_request(&messages);
    assert_eq!(small, tile);
    assert!(stale.is_closed());
    resumed.try_send(Surface::new(tile)).unwrap();
    cx.executor().advance_clock(FRAME_TIMEOUT);
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));

    let preview = active.read_with(cx, |view, _| view.player_bounds);
    toggle(cx);
    let (size, delayed) = next_frame_request(&messages);
    assert_eq!(size, full);
    cx.executor().advance_clock(FRAME_TIMEOUT);
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Single));
    assert_eq!(
        active.read_with(cx, |view, _| view.player_bounds),
        preview,
        "a late tile must not jump to the middle before expanding"
    );
    assert!(active.read_with(cx, |view, _| {
        view.picture()
            .is_some_and(|frame| frame.layout.slot == tile)
            && !view.pointer_ready()
    }));
    delayed.try_send(Surface::new(full)).unwrap();
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));
    assert!(active.read_with(cx, |view, _| view.player_bounds.size.width
        > preview.size.width));
}

#[gpui::test]
fn closing_a_grid_tab_moves_clicks_with_the_surviving_players(cx: &mut gpui::TestAppContext) {
    let (client, cx) = client_window(cx);
    let [(closed, _), (visible, _), _, _] = mounted_grid(&client, 3, cx);
    let upper_left = closed.read_with(cx, |view, _| view.player_bounds.center());
    cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
    cx.run_until_parked();
    cx.simulate_click(upper_left, Modifiers::none());
    cx.run_until_parked();
    client.read_with(cx, |client, cx| {
        assert_eq!(client.sessions[client.active].view, visible);
        assert_eq!(visible.read(cx).player_bounds.center(), upper_left);
    });
    assert!(cx.update(|window, cx| visible.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
fn a_click_hits_the_same_spot_even_if_the_player_skips_a_resize(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{
        Msg, Runtime, Surface,
        view::{Effect, ViewEvent, translate},
    };
    let (client, cx) = client_window(cx);
    cx.simulate_resize(size(px(960.), px(600.)));
    let (runtime, messages) = Runtime::observed();
    let active = cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.layout = Layout::Grid;
            client.sidebar.open = true;
            hold_player(client, Runtime::observed().0, window, cx);
            let tab = hold_player(client, runtime, window, cx);
            client.select(1, window, cx);
            tab
        })
    });
    cx.run_until_parked();
    let (original, frames) = next_frame_request(&messages);
    frames
        .try_send(Surface::fitted(original, Some(movie_stage())))
        .unwrap();
    cx.run_until_parked();
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.run_until_parked();
    let (larger, pending) = next_frame_request(&messages);
    assert!(larger.width() > original.width());
    let bounds = active.read_with(cx, |view, _| view.player_bounds);
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.simulate_resize(size(px(960.), px(600.)));
    cx.run_until_parked();
    assert!(pending.is_closed());
    let click = messages
        .try_iter()
        .find_map(|msg| match msg {
            Msg::View(event @ ViewEvent::MouseDown { .. }) => Some(event),
            _ => None,
        })
        .unwrap();
    for viewport in [larger, original].map(|slot| slot.fitted(Some(movie_stage()))) {
        let mut effects = Vec::new();
        translate(click.clone(), viewport, &mut effects);
        let Some(Effect::Event(ruffle_core::PlayerEvent::MouseDown { x, y, .. })) = effects.last()
        else {
            panic!("missing mouse press");
        };
        assert_eq!(
            (*x, *y),
            (
                f64::from(viewport.width()) / 2.,
                f64::from(viewport.height()) / 2.
            )
        );
    }
}

fn double_click(at: gpui::Point<gpui::Pixels>, cx: &mut gpui::VisualTestContext) {
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_event(gpui::MouseUpEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.run_until_parked();
}

#[gpui::test]
fn double_clicking_a_grid_tile_shows_that_account_single_without_clicking_its_game(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Msg, Surface, view::ViewEvent};
    let (client, cx) = client_window(cx);
    let [(first, _), (second, messages)] = mounted_grid(&client, 0, cx);
    let tile = second.read_with(cx, |view, _| view.player_bounds);
    let at = tile.center();
    double_click(at, cx);
    let mut requests = messages.try_iter().filter_map(|message| match message {
        Msg::View(ViewEvent::MouseDown { .. } | ViewEvent::MouseUp { .. }) => {
            panic!("double click reached the game")
        }
        Msg::Resize(size, Some(reply)) => Some((size, reply)),
        _ => None,
    });
    let (full, reply) = requests.next().unwrap();
    assert!(requests.next().is_none(), "focus also requested a resize");
    assert_eq!(second.read_with(cx, |view, _| view.player_bounds), tile);
    reply.try_send(Surface::new(full)).unwrap();
    cx.run_until_parked();
    client.read_with(cx, |client, cx| {
        assert!(client.layout == Layout::Single);
        assert_eq!(client.sessions[client.active].view, second);
        assert!(second.read(cx).pointer_ready());
        assert!(second.read(cx).player_bounds.size.width > tile.size.width);
        assert!(!first.read(cx).selected);
    });
}

#[gpui::test]
fn double_clicking_a_minimal_grid_tile_shows_that_account_single(cx: &mut gpui::TestAppContext) {
    use crate::automation::game_settings::RenderingMode;
    let (client, cx) = client_window(cx);
    let [_, (second, _)] = mounted_grid(&client, 0, cx);
    second.update(cx, |view, cx| {
        view.change_game_settings(|game| game.rendering.set(RenderingMode::Minimal), cx);
        view.sync_minimal_state();
    });
    cx.run_until_parked();
    let at = second.read_with(cx, |view, _| view.player_bounds.origin) + point(px(8.), px(8.));
    double_click(at, cx);
    client.read_with(cx, |client, _| {
        assert!(client.layout == Layout::Single);
        assert_eq!(client.sessions[client.active].view, second);
    });
}

#[gpui::test]
fn adding_a_grid_row_moves_hitboxes_even_while_the_new_tile_is_loading(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Runtime, Surface};
    let (client, cx) = client_window(cx);
    let [(_, a), (right, b)] = mounted_grid(&client, 0, cx);
    let original = right.read_with(cx, |view, _| view.player_bounds);
    let (third, c) = Runtime::observed();
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            hold_player(client, third, window, cx);
            client.show(window, cx);
        });
    });
    cx.run_until_parked();
    let (tile, delayed) = next_frame_request(&c);
    for messages in [&a, &b] {
        let (smaller, reply) = next_frame_request(messages);
        reply.try_send(Surface::new(smaller)).unwrap();
        cx.spawn(async move |_| reply.closed().await).detach();
    }
    cx.run_until_parked();
    let lower_right = original.center() + point(px(0.), original.size.height / 4.);
    cx.simulate_click(lower_right, Modifiers::none());
    cx.run_until_parked();
    assert!(!right.read_with(cx, |view, _| view.selected));
    assert!(delayed.try_send(Surface::new(tile)).is_ok());
    cx.run_until_parked();
    assert!(right.read_with(cx, |view, _| {
        view.pointer_ready() && view.player_bounds.center().y < original.center().y
    }));
}

#[gpui::test]
fn grid_reordering_keeps_each_player_with_its_hitbox_during_a_resize(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, a), (other, b)] = mounted_grid(&client, 0, cx);
    let check_positions = |cx: &mut gpui::VisualTestContext, index: usize| {
        client.read_with(cx, |client, cx| {
            assert_eq!(client.active, index);
            assert_eq!(client.sessions[index].view, active);
            let left = client.sessions[0].view.read(cx);
            let right = client.sessions[1].view.read(cx);
            assert!(left.player_bounds.origin.x < right.player_bounds.origin.x);
            for tab in [left, right] {
                assert!(tab.pointer_ready());
            }
        });
    };
    check_positions(cx, 0);
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_sidebar(window, cx)));
    cx.run_until_parked();
    let (first_size, first_frame) = next_frame_request(&a);
    let (second_size, second_frame) = next_frame_request(&b);
    assert_eq!(first_size, second_size);
    cx.update(|_, cx| client.update(cx, |client, cx| client.move_sessions(&[0], 1, cx)));
    cx.run_until_parked();
    client.read_with(cx, |client, _| assert_eq!(client.sessions[1].view, active));
    assert!(first_frame.try_send(Surface::new(first_size)).is_ok());
    assert!(second_frame.try_send(Surface::new(second_size)).is_ok());
    cx.run_until_parked();
    check_positions(cx, 1);
    cx.update(|_, cx| {
        client.update(cx, |client, cx| {
            client.move_sessions(&[1], 0, cx);
            assert_eq!(client.sessions[1].view, other);
        });
    });
    cx.run_until_parked();
    check_positions(cx, 0);
}

#[gpui::test]
fn switching_accounts_during_a_sidebar_resize_removes_the_outgoing_player(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(outgoing, messages), (selected, incoming)] = players(&client, Layout::Single, 0, cx);
    let (size, send) = next_frame_request(&messages);
    assert!(send.try_send(Surface::new(size)).is_ok());
    cx.run_until_parked();
    assert!(outgoing.read_with(cx, |view, _| view.pointer_ready()));
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_sidebar(window, cx)));
    cx.run_until_parked();
    let (smaller, late) = next_frame_request(&messages);
    cx.update(|window, cx| client.update(cx, |client, cx| client.select(1, window, cx)));
    cx.run_until_parked();
    assert!(!outgoing.read_with(cx, |view, _| view.pointer_ready()));
    let _ = late.try_send(Surface::new(smaller));
    let (size, send) = next_frame_request(&incoming);
    assert!(send.try_send(Surface::new(size)).is_ok());
    cx.run_until_parked();
    assert!(selected.read_with(cx, |view, _| view.pointer_ready()));
}

#[gpui::test]
fn a_hidden_tab_needs_a_fresh_frame_even_when_its_size_is_unchanged(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, messages), (hidden, incoming)] = mounted_grid(&client, 0, cx);
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    let (original, reply) = next_frame_request(&messages);
    let old = Surface::new(original);
    assert!(reply.try_send(old.clone()).is_ok());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));
    let select = |index, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| client.update(cx, |client, cx| client.select(index, window, cx)));
        cx.run_until_parked();
    };
    assert!(hidden.read_with(cx, |view, _| view.picture().is_some()));
    select(1, cx);
    let (other, frames) = next_frame_request(&incoming);
    cx.executor().advance_clock(FRAME_TIMEOUT);
    cx.run_until_parked();
    assert!(
        hidden.read_with(cx, |view, _| view.selected && view.picture().is_none()),
        "a slow account switch must not reveal an old grid preview"
    );
    frames.try_send(Surface::new(other)).unwrap();
    cx.run_until_parked();
    assert_eq!(client.read_with(cx, |client, _| client.active), 1);
    select(0, cx);
    let (again, late) = next_frame_request(&messages);
    assert_eq!(original, again);
    assert!(active.read_with(cx, |view, _| view.picture().is_none()
        && !view.pointer_ready()));
    select(1, cx);
    select(0, cx);
    let (again, latest) = next_frame_request(&messages);
    let current = Surface::new(again);
    assert!(latest.try_send(current.clone()).is_ok());
    cx.run_until_parked();
    assert!(late.try_send(old).is_err());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| {
        view.picture()
            .is_some_and(|frame| std::ptr::eq(&*frame.image, &*current.image))
            && view.pointer_ready()
    }));
}

#[gpui::test]
fn resuming_minimal_requires_a_fresh_frame(cx: &mut gpui::TestAppContext) {
    use crate::automation::game_settings::RenderingMode;
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, messages)] = players(&client, Layout::Single, 0, cx);
    let (viewport, reply) = next_frame_request(&messages);
    let picture = Surface::new(viewport);
    assert!(reply.try_send(picture.clone()).is_ok());
    cx.run_until_parked();
    active.update(cx, |view, cx| {
        view.change_game_settings(|game| game.rendering.set(RenderingMode::Minimal), cx);
        view.sync_minimal_state();
        view.change_game_settings(|game| game.rendering.resume(), cx);
    });
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));
    let (again, reply) = next_frame_request(&messages);
    assert_eq!(again, viewport);
    assert!(reply.try_send(picture).is_ok());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| !view.covering_minimal && view.pointer_ready()));
}

#[gpui::test]
fn leaving_a_minimal_tab_keeps_its_panel_until_the_next_game_is_ready(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{automation::game_settings::RenderingMode, ruffle::Surface};
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| bind_keys(cx));
    let [(first, _), (second, incoming)] = players(&client, Layout::Single, 0, cx);
    first.update(cx, |view, cx| {
        view.change_game_settings(|game| game.rendering.set(RenderingMode::Minimal), cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-2");
    cx.run_until_parked();
    let (slot, frames) = next_frame_request(&incoming);
    assert!(first.read_with(cx, |view, _| view.selected && view.covering_minimal));
    frames.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    assert!(second.read_with(cx, |view, _| view.selected && view.pointer_ready()));
}

#[gpui::test]
fn rapid_grid_switches_follow_the_last_request(cx: &mut gpui::TestAppContext) {
    let (client, cx) = client_window(cx);
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.set_layout(Layout::Grid, window, cx);
            assert!(client.layout == Layout::Grid);
            client.toggle_grid(window, cx);
        });
    });
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Single));
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));
}

#[gpui::test]
async fn a_background_start_leaves_the_layout_of_a_window_the_user_has_seen(
    cx: &mut gpui::TestAppContext,
) {
    let folder = crate::test_support::scratch("background-grid");
    crate::accounts::write_accounts(&folder, &["main"]);
    let script = folder.join("farm.ts");
    let mut setup = Setup::new(
        "Farm".into(),
        vec![AccountId::of("main")],
        vec![Step::of(&script)],
    );
    setup.launch = setups::Launch {
        new_window: true,
        grid: true,
    };
    crate::accounts::write_setups(&folder, vec![setup.clone()]);
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(folder.join("settings.json"), cx);
        crate::script_inputs::init(folder.join("inputs"), cx);
        init(folder.clone(), Armies::new(folder.join("armies")), cx);
    });
    let home = Home::Setup {
        id: setup.id(),
        name: "Farm".into(),
    };
    let start = async |attention, cx: &mut gpui::TestAppContext| {
        use crate::tabs::{
            access::PendingRuns,
            jobs::ResolvedStep,
            setup::{Conflicts, DispatchOutcome, dispatch},
        };
        let steps = vec![ResolvedStep {
            script: script.clone(),
            values: Default::default(),
            preset: None,
        }];
        let started = cx.update(|cx| {
            let accepted = PendingRuns::edit(cx).accept();
            dispatch(&setup, steps, Conflicts::Replace, attention, accepted, cx)
        });
        let Ok(started) = started else {
            panic!("the setup should start");
        };
        assert_eq!(started.await, DispatchOutcome::Reached);
        let window = cx.update(|cx| Client::home_window(&home, cx)).unwrap();
        let layout = window.read_with(cx, |client, _| client.layout).unwrap();
        (window, layout)
    };

    let seen = cx
        .update(|cx| Client::open(home.clone(), false, Attention::Front, cx))
        .await
        .unwrap();
    let (window, layout) = start(Attention::Background, cx).await;
    assert_eq!(window, seen);
    assert!(layout == Layout::Single);
    let (_, layout) = start(Attention::Front, cx).await;
    assert!(layout == Layout::Grid);

    seen.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    let (window, layout) = start(Attention::Background, cx).await;
    assert_ne!(window, seen);
    assert!(layout == Layout::Grid);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn grid_is_as_square_as_the_session_count_allows() {
    assert_eq!(grid_shape(1), (1, 1));
    assert_eq!(grid_shape(2), (2, 1));
    assert_eq!(grid_shape(3), (2, 2));
    assert_eq!(grid_shape(4), (2, 2));
    assert_eq!(grid_shape(5), (3, 2));
    assert_eq!(grid_shape(7), (3, 3));
}

#[gpui::test]
fn redact_shows_only_frames_drawn_after_the_game_hid_the_account(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(active, messages)] = players(&client, Layout::Single, 0, cx);
    let (viewport, frames) = next_frame_request(&messages);
    frames.try_send(Surface::new(viewport)).unwrap();
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));

    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.picture().is_none()));
    frames.try_send(Surface::new(viewport)).unwrap();
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.picture().is_none()
        && !view.pointer_ready()));
    let hidden = Surface::new(viewport).redacted();
    frames.try_send(hidden.clone()).unwrap();
    cx.run_until_parked();
    let shows = |frame: &Surface, cx: &mut gpui::VisualTestContext| {
        active.read_with(cx, |view, _| {
            view.picture()
                .is_some_and(|picture| std::ptr::eq(&*picture.image, &*frame.image))
        })
    };
    assert!(shows(&hidden, cx));
    assert!(active.read_with(cx, |view, _| view.pointer_ready()));

    cx.update(|_, cx| crate::settings::set_redact(false, cx));
    cx.run_until_parked();
    assert!(shows(&hidden, cx));
    let plain = Surface::new(viewport);
    frames.try_send(plain.clone()).unwrap();
    cx.run_until_parked();
    assert!(shows(&plain, cx));
}

#[gpui::test]
fn a_native_draw_can_use_a_completed_frame_before_the_foreground_task_runs(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(tab, messages)] = players(&client, Layout::Single, 0, cx);
    let (viewport, reply) = next_frame_request(&messages);
    let frame = Surface::render_stage(viewport, Some(movie_stage()), ruffle_core::Color::GREEN);
    cx.update(|window, cx| {
        reply.try_send(frame.clone()).unwrap();
        window.draw(cx).clear(cx);
        assert!(tab.read(cx).pointer_ready());
        let surfaces = &window.rendered_scene().surfaces;
        assert_eq!(surfaces.len(), 1);
        assert!(std::ptr::eq(&*surfaces[0].image_buffer, &*frame.image));
    });
}

#[gpui::test]
fn a_covered_window_keeps_the_switch_pending_until_it_can_draw(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    let [(first, a), (second, b)] = players(&client, Layout::Single, 0, cx);
    let (size, old) = next_frame_request(&a);
    old.try_send(Surface::new(size)).unwrap();
    cx.run_until_parked();
    cx.update(|window, cx| client.update(cx, |client, cx| client.select(1, window, cx)));
    cx.run_until_parked();
    let (initial, pending) = next_frame_request(&b);
    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    cx.simulate_resize(gpui::size(px(977.), px(592.)));
    cx.executor().advance_clock(FRAME_TIMEOUT * 10);
    cx.run_until_parked();
    cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    cx.run_until_parked();
    assert_eq!(client.read_with(cx, |client, _| client.active), 0);
    assert!(first.read_with(cx, |view, _| view.picture().is_some()
        && !view.pointer_ready()));
    let (latest, reply) = next_frame_request(&b);
    assert_ne!(latest, initial);
    assert!(pending.is_closed());
    reply
        .try_send(Surface::fitted(latest, Some(movie_stage())))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(client.read_with(cx, |client, _| client.active), 1);
    assert!(second.read_with(cx, |view, _| view.pointer_ready()));
}

#[gpui::test]
fn successive_window_sizes_make_progress_without_waiting_for_the_executor(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    cx.simulate_resize(size(px(801.), px(517.)));
    let [(tab, requests)] = players(&client, Layout::Single, 0, cx);
    let (original, first) = next_frame_request(&requests);
    let frame = |slot| Surface::fitted(slot, Some(movie_stage()));
    first.try_send(frame(original)).unwrap();
    cx.run_until_parked();
    let resize = |extent, cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(size(px(extent), px(720.)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    resize(860., cx);
    let (step, drawing) = next_frame_request(&requests);
    resize(910., cx);
    assert!(
        !drawing.is_closed(),
        "the game was still drawing the next size"
    );
    drawing.try_send(frame(step)).unwrap();
    resize(950., cx);
    assert_eq!(
        tab.read_with(cx, |view, _| view.picture().unwrap().layout.slot),
        step
    );
    let (latest, end) = next_frame_request(&requests);
    assert_eq!(latest.width(), 950 * latest.scale() as u32);
    end.try_send(frame(latest)).unwrap();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let view = tab.read(cx);
        assert_eq!(view.picture().unwrap().layout.slot, latest);
        assert_eq!(
            crate::windows::input::viewport(view.player_bounds, window.scale_factor()),
            Some(latest.fitted(Some(movie_stage())))
        );
    });
}

#[gpui::test]
fn a_late_hotkey_target_cannot_receive_input_or_replace_the_next_account(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Msg, Surface, view::ViewEvent};
    let (client, cx) = client_window(cx);
    let [(first, a), (middle, b), (last, c)] = players(&client, Layout::Single, 0, cx);
    let (size, frames) = next_frame_request(&a);
    frames.try_send(Surface::new(size)).unwrap();
    cx.run_until_parked();
    let at = first.read_with(cx, |view, _| view.player_bounds.center());
    let step = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| client.update(cx, |client, cx| client.step(1, window, cx)));
        cx.run_until_parked();
    };
    step(cx);
    let (middle_size, late) = next_frame_request(&b);
    step(cx);
    let (slot, fresh) = next_frame_request(&c);
    assert!(late.try_send(Surface::new(middle_size)).is_err());
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    for events in [&a, &b, &c] {
        assert!(
            !events
                .try_iter()
                .any(|msg| matches!(msg, Msg::View(ViewEvent::MouseDown { .. })))
        );
    }
    assert_eq!(client.read_with(cx, |client, _| client.active), 0);
    assert!(middle.read_with(cx, |view, _| view.picture().is_none()));
    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    fresh.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    assert!(first.read_with(cx, |view, _| view.picture().is_none()));
    assert!(!last.read_with(cx, |view, _| view.pointer_ready()));
    fresh.try_send(Surface::new(slot).redacted()).unwrap();
    cx.run_until_parked();
    assert_eq!(client.read_with(cx, |client, _| client.active), 2);
    assert!(last.read_with(cx, |view, _| view.pointer_ready()
        && view.picture().unwrap().redacted));
}

#[gpui::test]
fn changing_the_account_in_a_tab_retires_both_its_picture_and_pending_frames(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx, folder) = launching("new-player", cx);
    let [(tab, requests)] = players(&client, Layout::Single, 0, cx);
    tab.update(cx, |view, cx| view.signed_in(online_as("main"), cx));
    cx.run_until_parked();
    let (slot, old) = next_frame_request(&requests);
    old.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    assert!(tab.read_with(cx, |view, _| view.pointer_ready()));
    tab.update(cx, |view, cx| {
        old.try_send(Surface::new(slot)).unwrap();
        view.signed_in(online_as("alt"), cx);
    });
    cx.run_until_parked();
    assert!(old.is_closed());
    assert!(tab.read_with(cx, |view, _| view.picture().is_none()
        && !view.pointer_ready()));
    let (again, incoming) = next_frame_request(&requests);
    assert_eq!(again, slot);
    incoming.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    assert!(tab.read_with(cx, |view, _| view.pointer_ready()));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn game_text_fields_receive_keys_bound_to_shortcuts(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{Msg, Output, view::ViewEvent};

    let (client, cx) = client_window(cx);
    cx.update(|_, cx| {
        settings::set_shortcuts([(settings::Shortcut::Sidebar, Some("b".into()))].into(), cx);
        crate::windows::shortcuts::apply(cx);
    });
    let [(tab, messages)] = players(&client, Layout::Single, 0, cx);
    let (_exit, send, _stats) = super::shutdown::player_channels(&tab, cx);
    let wanted =
        |cx: &mut gpui::VisualTestContext| client.read_with(cx, |client, _| client.wanted());
    let before = wanted(cx);
    send.try_send(Output::TextFieldFocused(true)).unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("b");
    let handled = cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("ctrl-cmd-g").unwrap(), cx)
    });
    assert!(
        handled,
        "the key must not reach the native Grid View menu item"
    );
    assert!(wanted(cx) == before);
    let typed: String = messages
        .try_iter()
        .filter_map(|msg| match msg {
            Msg::View(ViewEvent::Text(text)) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(typed, "b");

    send.try_send(Output::TextFieldFocused(false)).unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("b");
    assert_ne!(wanted(cx).sidebar.open, before.sidebar.open);
}

#[gpui::test]
fn game_shortcuts_follow_the_requested_tab_before_its_first_frame(cx: &mut gpui::TestAppContext) {
    use crate::{
        domain::world::{Arrival, Location},
        ruffle::{Msg, Surface},
        session::Command,
        windows::OpenBank,
    };
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| {
        bind_keys(cx);
        cx.bind_keys([gpui::KeyBinding::new("cmd-b", OpenBank, None)]);
    });
    let [(first, a), (second, b)] = players(&client, Layout::Single, 0, cx);
    for tab in [&first, &second] {
        tab.update(cx, |tab, _| {
            tab.bar.located(Some(Arrival {
                location: Location {
                    map: "battleon".into(),
                    room: None,
                    house: None,
                    cell: "Enter".into(),
                    pad: "Spawn".into(),
                },
                identity: None,
                joined: true,
            }));
        });
    }
    let (slot, frames) = next_frame_request(&a);
    frames.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-2 cmd-b");
    let opened = |msg| matches!(msg, Msg::Command(Command::OpenBank));
    assert!(!a.try_iter().any(opened));
    assert!(b.try_iter().any(opened));
}

#[gpui::test]
fn closing_immediately_after_a_hotkey_targets_the_requested_tab(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| bind_keys(cx));
    let [(shown, requests), (_, incoming)] = players(&client, Layout::Single, 0, cx);
    let (slot, frames) = next_frame_request(&requests);
    frames.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-2 cmd-w");
    cx.run_until_parked();
    client.read_with(cx, |client, cx| {
        assert_eq!(client.sessions.len(), 1);
        assert_eq!(client.sessions[0].view, shown);
        assert!(shown.read(cx).picture().is_some());
    });
    assert!(next_frame_request(&incoming).1.is_closed());
}

#[gpui::test]
fn a_hotkey_during_grid_entry_changes_the_selection_without_cancelling_the_grid(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::Surface;
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| bind_keys(cx));
    let [(_, a), (second, b)] = players(&client, Layout::Single, 0, cx);
    let (slot, original) = next_frame_request(&a);
    original.try_send(Surface::new(slot)).unwrap();
    cx.run_until_parked();
    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    let (left, first_tile) = next_frame_request(&a);
    let (right, second_tile) = next_frame_request(&b);
    cx.simulate_keystrokes("cmd-2");
    cx.run_until_parked();
    first_tile.try_send(Surface::new(left)).unwrap();
    second_tile.try_send(Surface::new(right)).unwrap();
    cx.run_until_parked();
    assert!(second.read_with(cx, |view, _| view.tiled
        && view.selected
        && view.pointer_ready()));
}

#[gpui::test]
fn standard_game_settings_redraw_only_for_minimal_or_open_options(cx: &mut gpui::TestAppContext) {
    use crate::{
        automation::game_settings::RenderingMode,
        domain::world::{Arrival, Location},
        ruffle::Surface,
        windows::game_bar::ToggleOptionsMenu,
    };

    let (client, cx) = client_window(cx);
    cx.simulate_accessibility_activation();
    let [(active, messages)] = players(&client, Layout::Single, 0, cx);
    let (_exit, _outputs, _stats) = shutdown::player_channels(&active, cx);
    let (viewport, reply) = next_frame_request(&messages);
    let picture = Surface::new(viewport);
    assert!(reply.try_send(picture.clone()).is_ok());
    active.update(cx, |view, cx| {
        view.bar.located(Some(Arrival {
            location: Location {
                map: "battleon".into(),
                room: Some(1),
                house: None,
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            joined: true,
            identity: None,
        }));
        cx.notify();
    });
    cx.run_until_parked();

    let automation = active.read_with(cx, |view, _| view.automation.clone());
    let before_renders = client.read_with(cx, |client, _| client.renders);

    automation.update_game_settings(|s| {
        s.hide_players = true;
        s.walk_speed = 16;
    });
    automation.settle_frame_rate(37);
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        before_renders
    );

    cx.update(|window, cx| {
        window.focus(&active.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_some());
    let opened = crate::test_support::screen(cx);
    assert!(opened.contains("\"16\""), "{opened}");
    assert!(opened.contains("\"37\""), "{opened}");
    assert!(!opened.contains("\"20\""), "{opened}");
    assert!(!opened.contains("\"45\""), "{opened}");

    automation.update_game_settings(|s| s.walk_speed = 20);
    let updated_speed = crate::test_support::screen(cx);
    assert!(updated_speed.contains("\"20\""), "{updated_speed}");
    assert!(updated_speed.contains("\"37\""), "{updated_speed}");

    automation.settle_frame_rate(45);
    let updated_rate = crate::test_support::screen(cx);
    assert!(updated_rate.contains("\"45\""), "{updated_rate}");

    cx.update(|window, cx| {
        window.focus(&active.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_none());

    let after_close = client.read_with(cx, |client, _| client.renders);
    automation.update_game_settings(|s| s.walk_speed = 22);
    automation.settle_frame_rate(28);
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_close
    );

    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));

    let while_minimal = client.read_with(cx, |client, _| client.renders);
    automation.update_game_settings(|s| s.provoke_cell = true);
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        while_minimal
    );

    automation.update_game_settings(|s| s.rendering.resume());
    cx.run_until_parked();
    let (_, pending) = next_frame_request(&messages);
    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    assert!(pending.is_closed());
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));

    automation.update_game_settings(|s| s.rendering.resume());
    cx.run_until_parked();
    let (_, broken) = next_frame_request(&messages);
    drop(broken);
    cx.run_until_parked();
    assert!(cx.debug_bounds("retry-display").is_some());
    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    assert!(cx.debug_bounds("retry-display").is_none());
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));

    automation.update_game_settings(|s| s.rendering.resume());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));
    let (again, reply) = next_frame_request(&messages);
    assert_eq!(again, viewport);
    assert!(reply.try_send(picture.clone()).is_ok());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| !view.covering_minimal && view.pointer_ready()));

    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.update(|window, _| window.refresh());
    assert!(active.read_with(cx, |view, _| view.covering_minimal));
    automation.update_game_settings(|s| s.rendering.resume());
    cx.run_until_parked();
    let (recovered, reply) = next_frame_request(&messages);
    assert_eq!(recovered, viewport);
    assert!(reply.try_send(picture).is_ok());
    cx.run_until_parked();
    assert!(active.read_with(cx, |view, _| !view.covering_minimal && view.pointer_ready()));

    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    automation.update_game_settings(|s| s.rendering.resume());
    cx.update(|window, _| window.refresh());
    let (_, superseded) = next_frame_request(&messages);
    automation.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    assert!(superseded.is_closed());
    assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));
}

#[gpui::test]
fn background_minimal_resume_and_grid_options_watch_only_when_needed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        automation::game_settings::RenderingMode,
        domain::world::{Arrival, Location},
        ruffle::Surface,
        windows::game_bar::ToggleOptionsMenu,
    };

    let (client, cx) = client_window(cx);
    cx.simulate_accessibility_activation();
    let [(first, first_messages), (second, second_messages)] =
        players(&client, Layout::Single, 0, cx);
    let (_exit_first, _out_first, _stats_first) = shutdown::player_channels(&first, cx);
    let (_exit_second, _out_second, _stats_second) = shutdown::player_channels(&second, cx);
    let (slot, reply) = next_frame_request(&first_messages);
    assert!(reply.try_send(Surface::new(slot)).is_ok());
    for tab in [&first, &second] {
        tab.update(cx, |view, cx| {
            view.bar.located(Some(Arrival {
                location: Location {
                    map: "battleon".into(),
                    room: Some(1),
                    house: None,
                    cell: "Enter".into(),
                    pad: "Spawn".into(),
                },
                joined: true,
                identity: None,
            }));
            cx.notify();
        });
    }
    cx.run_until_parked();

    let bg = second.read_with(cx, |view, _| view.automation.clone());
    bg.update_game_settings(|s| s.rendering.set(RenderingMode::Minimal));
    cx.run_until_parked();
    bg.update_game_settings(|s| s.rendering.resume());
    cx.run_until_parked();
    let after_resume = client.read_with(cx, |client, _| client.renders);
    bg.update_game_settings(|s| s.walk_speed = 16);
    bg.update_game_settings(|s| s.walk_speed = 18);
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_resume
    );

    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    cx.run_until_parked();
    let (a_slot, a_reply) = next_frame_request(&first_messages);
    let (b_slot, b_reply) = next_frame_request(&second_messages);
    assert!(a_reply.try_send(Surface::new(a_slot)).is_ok());
    assert!(b_reply.try_send(Surface::new(b_slot)).is_ok());
    cx.run_until_parked();

    let active = first.read_with(cx, |view, _| view.automation.clone());
    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_some());
    active.update_game_settings(|s| s.walk_speed = 23);
    let updated_speed = crate::test_support::screen(cx);
    assert!(updated_speed.contains("\"23\""), "{updated_speed}");
    active.settle_frame_rate(41);
    let updated_rate = crate::test_support::screen(cx);
    assert!(updated_rate.contains("\"41\""), "{updated_rate}");

    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("options-form").is_none());
    let after_grid_close = client.read_with(cx, |client, _| client.renders);
    active.update_game_settings(|s| s.walk_speed = 25);
    active.settle_frame_rate(33);
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_grid_close
    );
}

#[gpui::test]
fn location_updates_redraw_only_for_live_transitions_or_open_popovers(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        domain::{
            player::Identity,
            world::{Arrival, JumpChoices, Location},
        },
        ruffle::{Msg, Surface},
        session::{Command, Output},
        tabs::jobs::Queue,
        windows::game_bar::{OpenJump, ToggleOptionsMenu},
    };

    let settings_dir = tempfile::tempdir().unwrap();
    let (client, cx) = client_window(cx);
    cx.update(|_, cx| crate::accounts::account_settings::init(settings_dir.path().into(), cx));
    cx.simulate_accessibility_activation();
    let [(first, first_messages), (second, second_messages)] =
        players(&client, Layout::Single, 0, cx);
    let (_exit_first, first_out, _stats_first) = shutdown::player_channels(&first, cx);
    let (_exit_second, second_out, _stats_second) = shutdown::player_channels(&second, cx);
    let (slot, reply) = next_frame_request(&first_messages);
    assert!(reply.try_send(Surface::new(slot)).is_ok());

    let main = account("main");
    let alt = account("alt");
    first.update(cx, |view, cx| view.adopt(&main, Queue::default(), cx));
    second.update(cx, |view, cx| view.adopt(&alt, Queue::default(), cx));
    first_out
        .try_send(
            Output::Connection(ConnectionStatus::Online {
                server: Some("Artix".into()),
                player: Identity {
                    name: "main".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                },
            })
            .into(),
        )
        .unwrap();
    second_out
        .try_send(
            Output::Connection(ConnectionStatus::Online {
                server: Some("Artix".into()),
                player: Identity {
                    name: "alt".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                },
            })
            .into(),
        )
        .unwrap();
    cx.run_until_parked();

    let arrival = |map: &str, cell: &str, joined: bool, guild: Option<&str>| {
        Output::Location(Some(Arrival {
            location: Location {
                map: map.into(),
                room: Some(1),
                house: None,
                cell: cell.into(),
                pad: "Spawn".into(),
            },
            joined,
            identity: Some(Identity {
                name: "main".into(),
                guild: guild.map(Into::into),
                level: Some(50),
                class: Some("Mage".into()),
            }),
        }))
        .into()
    };

    let before_bg_join = client.read_with(cx, |client, _| client.renders);
    second_out
        .try_send(
            Output::Location(Some(Arrival {
                location: Location {
                    map: "battleon".into(),
                    room: Some(1),
                    house: None,
                    cell: "Enter".into(),
                    pad: "Spawn".into(),
                },
                joined: true,
                identity: Some(Identity {
                    name: "alt".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                }),
            }))
            .into(),
        )
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        before_bg_join
    );

    let before_fg_join = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "Enter", true, None))
        .unwrap();
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.renders) > before_fg_join);

    let before_moves = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "r2", false, None))
        .unwrap();
    first_out
        .try_send(arrival("shadowattack", "Enter", true, None))
        .unwrap();
    second_out
        .try_send(
            Output::Location(Some(Arrival {
                location: Location {
                    map: "dage".into(),
                    room: Some(2),
                    house: None,
                    cell: "r3".into(),
                    pad: "Left".into(),
                },
                joined: true,
                identity: Some(Identity {
                    name: "alt".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                }),
            }))
            .into(),
        )
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        before_moves
    );
    first.read_with(cx, |view, _| {
        let place = view
            .seat
            .viewer()
            .get("main")
            .unwrap()
            .status
            .place
            .unwrap();
        assert_eq!(place.map, "shadowattack");
        assert_eq!(place.cell, "Enter");
    });

    let next_jump = |messages: &std::sync::mpsc::Receiver<Msg>| {
        messages.try_iter().find_map(|msg| match msg {
            Msg::Command(Command::JumpChoices {
                here,
                include_cells,
                reply,
            }) => Some((here, include_cells, reply)),
            _ => None,
        })
    };

    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(OpenJump), cx);
    });
    cx.run_until_parked();
    let (here, include_cells, reply) = next_jump(&first_messages).unwrap();
    assert_eq!((here.cell.as_str(), include_cells), ("Enter", true));
    reply
        .try_send(Some(JumpChoices {
            cells: Some(vec!["Enter".into(), "r2".into()]),
            pads: vec!["Spawn".into()],
        }))
        .unwrap();
    cx.run_until_parked();

    let before_guild = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("shadowattack", "Enter", false, Some("Guild")))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        before_guild
    );

    first_out
        .try_send(arrival("shadowattack", "r2", false, None))
        .unwrap();
    cx.run_until_parked();
    let (here, include_cells, _reply) = next_jump(&first_messages).unwrap();
    assert_eq!((here.cell.as_str(), include_cells), ("r2", false));

    first_out
        .try_send(arrival("battleon", "Enter", true, None))
        .unwrap();
    cx.run_until_parked();
    let (here, include_cells, _reply) = next_jump(&first_messages).unwrap();
    assert_eq!((here.cell.as_str(), include_cells), ("Enter", true));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let after_jump_close = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "r3", false, None))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_jump_close
    );
    assert!(next_jump(&first_messages).is_none());

    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    let before_guild = crate::test_support::screen(cx);
    assert!(!before_guild.contains("Shadow Guild"), "{before_guild}");
    let before_move = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "r4", false, None))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        before_move
    );
    first_out
        .try_send(arrival("battleon", "r4", false, Some("Shadow Guild")))
        .unwrap();
    let after_guild = crate::test_support::screen(cx);
    assert!(after_guild.contains("Shadow Guild"), "{after_guild}");
    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    let after_options_close = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "r4", false, Some("Shadow Guild")))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_options_close
    );

    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    cx.run_until_parked();
    let (a_slot, a_reply) = next_frame_request(&first_messages);
    let (b_slot, b_reply) = next_frame_request(&second_messages);
    assert!(a_reply.try_send(Surface::new(a_slot)).is_ok());
    assert!(b_reply.try_send(Surface::new(b_slot)).is_ok());
    cx.run_until_parked();

    cx.update(|window, cx| {
        window.focus(&first.focus_handle(cx), cx);
        window.dispatch_action(Box::new(OpenJump), cx);
    });
    cx.run_until_parked();
    let (_, _, reply) = next_jump(&first_messages).unwrap();
    reply
        .try_send(Some(JumpChoices {
            cells: Some(vec!["Enter".into(), "r4".into(), "r5".into()]),
            pads: vec!["Spawn".into()],
        }))
        .unwrap();
    cx.run_until_parked();
    first_out
        .try_send(arrival("battleon", "r5", false, Some("Shadow Guild")))
        .unwrap();
    cx.run_until_parked();
    let (here, include_cells, _) = next_jump(&first_messages).unwrap();
    assert_eq!((here.cell.as_str(), include_cells), ("r5", false));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let after_grid_jump = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(arrival("battleon", "r6", false, Some("Shadow Guild")))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_grid_jump
    );

    let before_leave = client.read_with(cx, |client, _| client.renders);
    first_out.try_send(Output::Location(None).into()).unwrap();
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.renders) > before_leave);
}

#[gpui::test]
fn auto_relogin_reports_and_grid_popover_redraw_only_when_needed(cx: &mut gpui::TestAppContext) {
    use crate::{
        automation::auto_relogin::Report, ruffle::Surface, session::Output,
        windows::game_bar::ToggleOptionsMenu,
    };

    let (client, cx) = client_window(cx);
    cx.simulate_accessibility_activation();
    let [(first, first_messages), (second, second_messages)] =
        players(&client, Layout::Single, 0, cx);
    let (_exit_first, first_out, _stats_first) = shutdown::player_channels(&first, cx);
    let (_exit_second, second_out, _stats_second) = shutdown::player_channels(&second, cx);
    let (slot, reply) = next_frame_request(&first_messages);
    assert!(reply.try_send(Surface::new(slot)).is_ok());
    cx.run_until_parked();

    let before_bg = client.read_with(cx, |client, _| client.renders);
    second_out
        .try_send(Output::AutoRelogin(Report::LoginCaptured).into())
        .unwrap();
    second_out
        .try_send(Output::AutoRelogin(Report::Servers(vec!["Artix".into()])).into())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(client.read_with(cx, |client, _| client.renders), before_bg);
    assert!(second.read_with(cx, |view, cx| view.login_captured
        && *view.servers.read(cx) == ["Artix"]));

    let before_capture = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(Output::AutoRelogin(Report::LoginCaptured).into())
        .unwrap();
    cx.run_until_parked();
    let after_capture = client.read_with(cx, |client, _| client.renders);
    assert!(after_capture > before_capture);

    first_out
        .try_send(Output::AutoRelogin(Report::LoginCaptured).into())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_capture
    );

    let before_servers = client.read_with(cx, |client, _| client.renders);
    first_out
        .try_send(Output::AutoRelogin(Report::Servers(vec!["Artix".into()])).into())
        .unwrap();
    cx.run_until_parked();
    let after_servers = client.read_with(cx, |client, _| client.renders);
    assert_eq!(after_servers, before_servers);

    first_out
        .try_send(Output::AutoRelogin(Report::Servers(vec!["Artix".into()])).into())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_servers
    );

    cx.update(|window, cx| client.update(cx, |client, cx| client.select(1, window, cx)));
    cx.run_until_parked();
    let (second_slot, second_reply) = next_frame_request(&second_messages);
    assert!(second_reply.try_send(Surface::new(second_slot)).is_ok());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.focus(&second.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("right");
    let second_relogin = crate::test_support::screen(cx);
    assert!(
        second_relogin.contains("Last server"),
        "selecting the background tab should enable Auto relogin: {second_relogin}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
    cx.run_until_parked();
    let (a_slot, a_reply) = next_frame_request(&first_messages);
    let (b_slot, b_reply) = next_frame_request(&second_messages);
    assert!(a_reply.try_send(Surface::new(a_slot)).is_ok());
    assert!(b_reply.try_send(Surface::new(b_slot)).is_ok());
    cx.run_until_parked();

    let fg = second.read_with(cx, |view, _| view.automation.clone());
    cx.update(|window, cx| {
        window.focus(&second.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("right");
    let grid_open = crate::test_support::screen(cx);
    assert!(!grid_open.contains("Gravelyn"), "{grid_open}");
    assert!(grid_open.contains("Server: Last server"), "{grid_open}");
    second_out
        .try_send(Output::AutoRelogin(Report::Servers(vec!["Twig".into()])).into())
        .unwrap();
    cx.run_until_parked();
    crate::test_support::press(cx, "tab space");
    let choices = crate::test_support::screen(cx);
    assert!(
        choices.contains("Twig") && !choices.contains("Artix"),
        "{choices}"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    fg.update_auto_relogin(|s| s.server = Some("Gravelyn".into()));
    let grid_updated = crate::test_support::screen(cx);
    assert!(grid_updated.contains("Gravelyn"), "{grid_updated}");

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let after_grid_close = client.read_with(cx, |client, _| client.renders);
    fg.update_auto_relogin(|s| s.server = Some("Yorumi".into()));
    cx.run_until_parked();
    assert_eq!(
        client.read_with(cx, |client, _| client.renders),
        after_grid_close
    );
}
