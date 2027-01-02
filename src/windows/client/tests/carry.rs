use gpui::{AnyWindowHandle, MouseUpEvent, TestAppContext, VisualTestContext};

use super::{
    super::carry::{CARD_OUTSTAYS, Card, Moving},
    shutdown::player_channels,
    tabs::init_tool_windows,
    *,
};
use mira_ui::primitives::Guests;

type Game = WindowHandle<Client>;

const GRAB: gpui::Point<Pixels> = point(px(60.0), px(23.0));
const SLOT: gpui::Size<Pixels> = size(px(159.0), px(48.0));
const HELD_BELOW_CENTER: gpui::Point<Pixels> = point(px(0.0), px(6.0));

async fn game_at(x: f32, names: &[&str], cx: &mut TestAppContext) -> Game {
    let opening = cx.update(|cx| {
        cx.default_global::<TabRegistry>().detached = true;
        let mut options = window_options(&Home::Shared, Attention::Front, cx);
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
            point(px(x), px(0.0)),
            size(px(960.0), px(588.0)),
        )));
        let resources = TabRegistry::resources(cx).unwrap().clone();
        Client::create(options, false, resources, cx)
    });
    let game = opening.await.unwrap();
    cx.update(|cx| Client::enroll(Home::Shared, game, true, cx).unwrap());
    for name in names {
        hold(game, name, cx);
    }
    game.update(cx, |client, window, cx| {
        client.show(window, cx);
        window.activate_window();
    })
    .unwrap();
    cx.run_until_parked();
    game
}

fn hold(game: Game, name: &str, cx: &mut TestAppContext) -> Entity<PlayerView> {
    let tab = game.update(cx, |client, window, cx| {
        let tab = cx.new(|cx| PlayerView::detached(window, cx));
        client.hold(tab.clone(), window, cx);
        tab
    });
    let tab = tab.unwrap();
    tab.update(cx, |tab, cx| {
        tab.adopt(&account(name), Queue::default(), cx)
    });
    tab
}

fn names(game: Game, cx: &mut TestAppContext) -> Vec<String> {
    game.update(cx, |client, _, cx| {
        let titled = client.titled_views(cx).into_iter();
        titled.map(|(_, title)| title.to_string()).collect()
    })
    .unwrap()
}

fn active(game: Game, cx: &mut TestAppContext) -> String {
    game.update(cx, |client, _, cx| {
        client.active_view(cx).unwrap().1.to_string()
    })
    .unwrap()
}

fn games(cx: &mut TestAppContext) -> Vec<Game> {
    cx.update(|cx| Client::live(cx).map(|game| game.handle).collect())
}

fn row(game: Game, index: usize, cx: &mut TestAppContext) -> gpui::Point<Pixels> {
    game.update(cx, |client, _, _| {
        client.tab_scroll.bounds_for_item(index).unwrap().center()
    })
    .unwrap()
}

struct Hand {
    window: VisualTestContext,
    at: gpui::Point<Pixels>,
}

impl Hand {
    fn over(game: Game, cx: &mut TestAppContext) -> Self {
        Self {
            window: VisualTestContext::from_window(game.into(), cx),
            at: point(px(0.0), px(0.0)),
        }
    }

    fn click(&mut self, at: gpui::Point<Pixels>, modifiers: Modifiers) {
        self.window.simulate_click(at, modifiers);
        self.window.run_until_parked();
    }

    fn grab(&mut self, at: gpui::Point<Pixels>) {
        self.window
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        self.drag(at + HELD_BELOW_CENTER);
    }

    fn drag(&mut self, at: gpui::Point<Pixels>) {
        self.at = at;
        self.window
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.window.run_until_parked();
    }

    fn release(&mut self) {
        self.window
            .simulate_mouse_up(self.at, MouseButton::Left, Modifiers::none());
        self.window.run_until_parked();
    }
}

fn cards(cx: &mut TestAppContext) -> usize {
    let windows = cx.windows().into_iter();
    windows
        .filter(|window| window.downcast::<Card>().is_some())
        .count()
}

fn let_the_card_go(cx: &mut TestAppContext) {
    cx.executor().advance_clock(CARD_OUTSTAYS);
    cx.run_until_parked();
}

fn hosts(game: Game, cx: &mut TestAppContext) -> bool {
    game.update(cx, |client, _, _| client.visit.is_some())
        .unwrap()
}

#[gpui::test]
async fn a_tab_dragged_out_gets_its_own_window_under_the_pointer(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let game = game_at(0.0, &["main", "alt", "third"], cx).await;
    let grabbed = row(game, 1, cx);
    let mut hand = Hand::over(game, cx);
    hand.grab(grabbed);
    assert_eq!(cards(cx), 1);
    hand.drag(point(px(600.0), px(300.0)));
    assert_eq!(cards(cx), 1);
    assert_eq!(names(game, cx).len(), 3, "nothing moves before the drop");
    hand.release();

    assert_eq!(cards(cx), 0);
    let open = games(cx);
    assert_eq!(open.len(), 2);
    let (torn, left) = (open[0], open[1]);
    assert_eq!(left, game);
    assert_eq!(names(torn, cx), ["alt"]);
    assert_eq!(names(game, cx), ["main", "third"]);
    assert_eq!(active(game, cx), "main");
    let landed = row(torn, 0, cx);
    torn.update(cx, |_, window, _| {
        assert!(window.is_window_active());
        assert_eq!(window.bounds().size, size(px(960.0), px(588.0)));
        assert_eq!(
            window.bounds().origin + landed + HELD_BELOW_CENTER,
            point(px(600.0), px(300.0))
        );
    })
    .unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn tabs_dropped_on_another_sidebar_fill_the_gap_that_opened_there(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt", "third"], cx).await;
    let target = game_at(1000.0, &["one", "two"], cx).await;
    let (first, third) = (row(source, 0, cx), row(source, 2, cx));
    let between = row(target, 1, cx) + point(px(1000.0), third.y - first.y - px(56.0));
    let mut hand = Hand::over(source, cx);
    hand.click(third, Modifiers::command());
    hand.grab(third);
    hand.drag(between);
    assert!(hosts(target, cx));
    let below = row(target, 1, cx).y + px(400.0);
    let edge = 1000.0 + f32::from(Theme::dark().layout.sidebar);
    hand.drag(point(px(edge + 20.0), below));
    assert!(hosts(target, cx), "a small slip keeps the tabs in the list");
    hand.drag(point(px(edge + 40.0), below));
    assert!(!hosts(target, cx), "over the game, not the tabs");
    target
        .update(cx, |_, window, _| {
            let everything = Bounds::new(point(px(0.0), px(0.0)), window.viewport_size());
            assert!(!everything.contains(&window.mouse_position()));
        })
        .unwrap();
    hand.drag(between);
    hand.release();

    assert!(!hosts(target, cx));
    assert_eq!(names(target, cx), ["one", "main", "third", "two"]);
    assert_eq!(active(target, cx), "main");
    assert_eq!(names(source, cx), ["alt"]);
    assert_eq!(games(cx), [target, source]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn tabs_flung_onto_a_sidebar_between_two_frames_land_where_they_were_let_go(
    cx: &mut TestAppContext,
) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt"], cx).await;
    let target = game_at(1000.0, &["one", "two"], cx).await;
    let grabbed = row(source, 1, cx);
    let second = row(target, 1, cx) + point(px(1000.0), px(0.0));
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.at = second;
    hand.release();
    assert_eq!(names(target, cx), ["one", "alt", "two"]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_drag_redraws_another_window_only_as_it_moves_there(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let source = game_at(0.0, &["main", "alt"], cx).await;
    let target = game_at(1000.0, &["one", "two"], cx).await;
    let grabbed = row(source, 1, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    let mut redraws = |path: [(f32, f32); 4]| {
        hand.drag(point(px(path[0].0), px(path[0].1)));
        let renders =
            |cx: &mut TestAppContext| target.update(cx, |client, _, _| client.renders).unwrap();
        let before = renders(cx);
        for (x, y) in path {
            hand.drag(point(px(x), px(y)));
        }
        renders(cx) - before
    };
    let desktop = [
        (980.0, 100.0),
        (982.0, 104.0),
        (984.0, 108.0),
        (986.0, 112.0),
    ];
    assert_eq!(redraws(desktop), 0);
    let over_the_game = [
        (1600.0, 300.0),
        (1604.0, 300.0),
        (1608.0, 300.0),
        (1612.0, 300.0),
    ];
    assert_eq!(redraws(over_the_game), 0);
    let along_the_list = [
        (1100.0, 60.0),
        (1100.0, 64.0),
        (1100.0, 68.0),
        (1100.0, 72.0),
    ];
    assert_eq!(redraws(along_the_list), 4, "one per move");
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_hidden_sidebar_shows_over_the_game_while_tabs_are_held_above_it(
    cx: &mut TestAppContext,
) {
    let folder = init_tool_windows(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let source = game_at(0.0, &["main", "alt"], cx).await;
    let target = game_at(1000.0, &["one"], cx).await;
    let game_area = |cx: &mut TestAppContext| {
        target
            .update(cx, |client, window, cx| {
                assert!(!client.sidebar.open, "the sidebar stays hidden");
                client.games_area(window, cx)
            })
            .unwrap()
    };
    let peeks = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        target
            .update(cx, |client, _, _| client.peek.is_some())
            .unwrap()
    };
    target
        .update(cx, |client, window, cx| client.toggle_sidebar(window, cx))
        .unwrap();
    let before = game_area(cx);
    let grabbed = row(source, 1, cx);
    let over_game = point(px(1600.0), px(300.0));
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(over_game);
    assert!(peeks(cx) && !hosts(target, cx));
    assert_eq!(game_area(cx), before, "the game was resized");
    hand.drag(point(px(980.0), px(300.0)));
    assert!(!peeks(cx), "the pointer left the window");

    hand.drag(over_game);
    let one = row(target, 0, cx);
    hand.drag(one + point(px(1000.0), px(40.0)));
    assert!(hosts(target, cx));
    hand.release();
    assert_eq!(names(target, cx), ["one", "alt"]);
    assert!(peeks(cx), "it stays while the tab settles");
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!peeks(cx));
    assert_eq!(game_area(cx), before);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn escape_and_dragging_back_leave_every_tab_where_it_was(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt"], cx).await;
    let target = game_at(1000.0, &["one"], cx).await;
    let grabbed = row(source, 1, cx);
    let over = row(target, 0, cx) + point(px(1000.0), px(0.0));
    let mut hand = Hand::over(source, cx);
    enum Cancel {
        Escape,
        DragBack,
        UnseenRelease {
            over: gpui::Point<Pixels>,
            seen_by: Game,
            at: gpui::Point<Pixels>,
        },
    }
    let unseen = |over, seen_by| {
        let beside = if seen_by == target {
            px(1000.0)
        } else {
            px(0.0)
        };
        Cancel::UnseenRelease {
            over,
            seen_by,
            at: over - point(beside, px(0.0)),
        }
    };
    for cancel in [
        Cancel::Escape,
        Cancel::DragBack,
        unseen(over, source),
        unseen(over, target),
        unseen(point(px(1600.0), px(300.0)), target),
    ] {
        hand.grab(grabbed);
        hand.drag(over);
        assert!(hosts(target, cx));
        assert_eq!(cards(cx), 1);
        match cancel {
            Cancel::Escape => hand.window.simulate_keystrokes("escape"),
            Cancel::DragBack => hand.drag(grabbed),
            Cancel::UnseenRelease { over, seen_by, at } => {
                hand.drag(over);
                let mut window = VisualTestContext::from_window(seen_by.into(), cx);
                window.simulate_mouse_move(at, None, Modifiers::none());
                window.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
                window.run_until_parked();
                assert_eq!(cards(cx), 0);
            }
        }
        assert!(!hosts(target, cx));
        hand.release();
        let_the_card_go(cx);
        assert_eq!(cards(cx), 0);
        assert_eq!(names(source, cx), ["main", "alt"]);
        assert_eq!(names(target, cx), ["one"]);
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_window_closes_once_its_last_tab_lands_elsewhere_but_never_tears_itself(
    cx: &mut TestAppContext,
) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main"], cx).await;
    let target = game_at(1000.0, &[], cx).await;
    let grabbed = row(source, 0, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(point(px(600.0), px(300.0)));
    hand.release();
    assert_eq!(names(source, cx), ["main"]);
    assert_eq!(games(cx).len(), 2, "its only tab already has a window");

    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(200.0)));
    hand.release();
    let_the_card_go(cx);
    assert_eq!(games(cx), [target]);
    assert_eq!(names(target, cx), ["main"]);
    assert_eq!(cx.windows(), [target.into()]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_player_streams_and_reports_from_its_new_window_after_the_old_one_closes(
    cx: &mut TestAppContext,
) {
    use crate::ruffle::{Msg, Output, Runtime, Surface, view::ViewEvent};
    let folder = init_tool_windows(cx);
    cx.update(|cx| account_settings::init(folder.join("characters"), cx));
    let source = game_at(0.0, &[], cx).await;
    let target = game_at(1000.0, &["one"], cx).await;
    let (runtime, messages) = Runtime::observed();
    let tab = source
        .update(cx, |client, window, cx| {
            let tab = hold_player(client, runtime, window, cx);
            client.show(window, cx);
            window.activate_window();
            tab
        })
        .unwrap();
    cx.run_until_parked();
    let (_exit, send, _stats) =
        player_channels(&tab, &mut VisualTestContext::from_window(source.into(), cx));
    let (_, old) = next_frame_request(&messages);
    let grabbed = row(source, 0, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(400.0)));
    hand.release();
    assert_eq!(games(cx), [target]);
    assert!(old.is_closed(), "the old window still takes frames");

    let sent: Vec<_> = messages.try_iter().collect();
    let hidden = sent.iter().position(|sent| matches!(sent, Msg::Hide));
    let shown = sent
        .iter()
        .position(|sent| matches!(sent, Msg::Resize(_, Some(_))));
    assert!(hidden.is_some() && hidden < shown);
    assert!(
        sent.iter()
            .any(|sent| matches!(sent, Msg::View(ViewEvent::Focus(false))))
    );
    let (viewport, frames) = sent
        .into_iter()
        .find_map(|sent| match sent {
            Msg::Resize(viewport, Some(reply)) => Some((viewport, reply)),
            _ => None,
        })
        .unwrap();
    frames.try_send(Surface::new(viewport)).unwrap();
    send.try_send(crate::session::Output::Connection(online_as("main")).into())
        .unwrap();
    cx.run_until_parked();
    tab.read_with(cx, |tab, _| {
        assert!(tab.pointer_ready(), "no frame reached the new window");
        assert!(tab.online(), "the player's reports stopped");
    });

    let its_row = row(target, 1, cx);
    messages.try_iter().for_each(drop);
    let mut hand = Hand::over(target, cx);
    hand.grab(its_row);
    hand.drag(point(px(500.0), px(300.0)));
    hand.drag(point(px(520.0), px(300.0)));
    hand.drag(its_row);
    hand.release();
    let third = game_at(2000.0, &["two", "three"], cx).await;
    let from_there = row(third, 0, cx);
    let past_the_edge = f32::from(Theme::dark().layout.sidebar) + 20.0;
    let mut hand = Hand::over(third, cx);
    hand.grab(from_there);
    hand.drag(point(px(-900.0), its_row.y));
    hand.drag(point(px(past_the_edge - 1000.0), its_row.y));
    hand.release();
    assert_eq!(names(target, cx).len(), 3);
    assert!(
        messages.try_iter().all(|sent| !matches!(
            sent,
            Msg::View(ViewEvent::MouseMove(_) | ViewEvent::MouseUp { .. })
        )),
        "the game saw the drag pass over it"
    );

    send.try_send(Output::FullScreen(true)).unwrap();
    cx.run_until_parked();
    target
        .update(cx, |_, window, _| assert!(window.is_fullscreen()))
        .unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_tab_waiting_to_log_in_keeps_waiting_in_its_new_window(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main"], cx).await;
    let target = game_at(1000.0, &[], cx).await;
    let waiting = hold(source, "alt", cx);
    waiting.update(cx, |tab, cx| {
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx)
    });
    let alt = account("alt").id();
    for name in ["sooner", "alt"] {
        source
            .update(cx, |client, window, cx| {
                client.launch(&account(name), Attention::Background, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
    }
    let grabbed = row(source, 1, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(200.0)));
    hand.release();
    assert_eq!(names(target, cx), ["alt"]);
    let waits = |game: Game, cx: &mut TestAppContext| {
        game.update(cx, |client, _, _| {
            let pacing = client.group.launches.pacing.is_some();
            (client.waiting(&alt), pacing)
        })
        .unwrap()
    };
    assert_eq!(waits(source, cx).0, None);
    assert_eq!(waits(target, cx), (Some((1, 1)), true));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_tool_goes_where_the_tab_it_shows_goes(cx: &mut TestAppContext) {
    use crate::windows::{environment::Environment, packets::Packets, single_window::shown};
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt", "third"], cx).await;
    let target = game_at(1000.0, &[], cx).await;
    let alt = source
        .update(cx, |client, _, _| client.sessions[1].view.clone())
        .unwrap();
    cx.update(|cx| {
        let client = source.entity(cx).unwrap();
        Tool::Environment.open(client.clone(), ToolTarget::Pinned(alt.entity_id()), cx);
        Tool::Packets.open(client, ToolTarget::Selected, cx);
    });
    cx.run_until_parked();
    let environment = cx.update(|cx| shown::<Environment>(cx).unwrap());
    let packets = cx.update(|cx| shown::<Packets>(cx).unwrap());
    let homes = |cx: &mut TestAppContext| {
        use crate::windows::shown_tab::TabTool as _;
        let environment = environment.update(cx, |tool, _, _| {
            let tab = tool.binding();
            assert_eq!(tab.shown.as_ref().unwrap().id, alt.entity_id());
            tab.client.entity_id()
        });
        let packets = packets.update(cx, |tool, _, _| tool.binding().client.entity_id());
        (environment.unwrap(), packets.unwrap())
    };
    let id =
        |game: Game, cx: &mut TestAppContext| cx.update(|cx| game.entity(cx).unwrap().entity_id());
    let (from, to) = (id(source, cx), id(target, cx));
    alt.read_with(cx, |tab, _| tab.automation.set_capture(true));

    let grabbed = row(source, 1, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(400.0)));
    hand.release();
    assert_eq!(homes(cx), (to, from));

    let grabbed = row(source, 0, cx);
    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(400.0)));
    hand.release();
    assert_eq!(homes(cx), (to, to));
    assert_eq!(names(source, cx), ["third"]);

    packets
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(!alt.read_with(cx, |tab, _| tab.automation.capturing()));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn closing_packets_stops_a_capture_in_a_tab_that_left_its_window(cx: &mut TestAppContext) {
    use crate::windows::{packets::Packets, single_window::shown};
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt"], cx).await;
    game_at(1000.0, &[], cx).await;
    let alt = source
        .update(cx, |client, _, _| client.sessions[1].view.clone())
        .unwrap();
    cx.update(|cx| {
        Tool::Packets.open(source.entity(cx).unwrap(), ToolTarget::Selected, cx);
    });
    cx.run_until_parked();
    alt.read_with(cx, |tab, _| tab.automation.set_capture(true));
    let grabbed = row(source, 1, cx);
    let mut hand = Hand::over(source, cx);
    hand.grab(grabbed);
    hand.drag(point(px(1100.0), px(400.0)));
    hand.release();
    let packets = cx.update(|cx| shown::<Packets>(cx).unwrap());
    packets
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(!alt.read_with(cx, |tab, _| tab.automation.capturing()));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn picked_tabs_close_together_and_a_plain_click_drops_the_picks(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    cx.update(bind_keys);
    let game = game_at(0.0, &["a", "b", "c", "d", "e"], cx).await;
    let rows: Vec<_> = (0..5).map(|index| row(game, index, cx)).collect();
    let picked = |cx: &mut TestAppContext| {
        game.update(cx, |client, _, _| client.picked_rows().to_vec())
            .unwrap()
    };
    let mut hand = Hand::over(game, cx);
    hand.click(rows[2], Modifiers::shift());
    assert_eq!(picked(cx), [0, 1, 2]);
    hand.click(rows[1], Modifiers::command());
    hand.click(rows[4], Modifiers::command());
    assert_eq!(picked(cx), [0, 2, 4]);
    hand.click(rows[3], Modifiers::none());
    assert_eq!(active(game, cx), "d");
    assert!(picked(cx).is_empty());

    hand.click(rows[1], Modifiers::command());
    hand.window.simulate_keystrokes("cmd-w");
    hand.window.run_until_parked();
    assert_eq!(names(game, cx), ["a", "c", "e"]);
    assert!(picked(cx).is_empty());

    hand.click(rows[0], Modifiers::command());
    hand.window.simulate_keystrokes("cmd-t cmd-w");
    hand.window.run_until_parked();
    assert_eq!(names(game, cx), ["a", "c", "e"]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn hiding_the_sidebar_or_closing_the_window_under_a_drag_puts_everything_away(
    cx: &mut TestAppContext,
) {
    let folder = init_tool_windows(cx);
    let source = game_at(0.0, &["main", "alt"], cx).await;
    let target = game_at(1000.0, &["one"], cx).await;
    let grabbed = row(source, 1, cx);
    let mut hand = Hand::over(source, cx);
    for closes in [false, true] {
        hand.grab(grabbed);
        hand.drag(point(px(1100.0), px(60.0)));
        assert!(hosts(target, cx));
        source
            .update(cx, |client, window, cx| match closes {
                true => window.remove_window(),
                false => client.toggle_sidebar(window, cx),
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!hosts(target, cx));
        assert_eq!(cards(cx), 0);
        assert!(!cx.update(|cx| cx.has_active_drag()));
        assert_eq!(names(target, cx), ["one"]);
        if !closes {
            hand.release();
            source
                .update(cx, |client, window, cx| client.toggle_sidebar(window, cx))
                .unwrap();
            cx.run_until_parked();
        }
    }
    assert_eq!(cx.windows(), [target.into()]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn a_tab_closing_as_another_is_dropped_leaves_the_rest_in_order(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let game = game_at(0.0, &["a", "b", "c"], cx).await;
    let (first, last) = (row(game, 0, cx), row(game, 2, cx));
    let mut hand = Hand::over(game, cx);
    hand.grab(first);
    hand.drag(last + HELD_BELOW_CENTER);
    let client = cx.update(|cx| game.entity(cx).unwrap());
    AnyWindowHandle::from(game)
        .update(cx, |_, window, cx| {
            client.update(cx, |client, cx| client.close_session(2, window, cx));
            let release = MouseUpEvent {
                button: MouseButton::Left,
                position: last,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::MouseUp(release), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(names(game, cx), ["a", "b"]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn moving_a_game_keeps_its_picture_but_retires_the_old_windows_input_and_frames(
    cx: &mut TestAppContext,
) {
    use crate::ruffle::{Runtime, Surface};
    let folder = init_tool_windows(cx);
    let game = game_at(0., &["main"], cx).await;
    let (runtime, requests) = Runtime::observed();
    let tab = game
        .update(cx, |client, window, cx| {
            let tab = hold_player(client, runtime, window, cx);
            client.select(1, window, cx);
            tab
        })
        .unwrap();
    cx.run_until_parked();
    let (slot, source) = next_frame_request(&requests);
    let picture = Surface::fitted(slot, Some(movie_stage()));
    source.try_send(picture.clone()).unwrap();
    cx.run_until_parked();
    assert!(tab.read_with(cx, |view, _| view.pointer_ready()));
    Hand::over(game, cx).window.dispatch_action(MoveToNewWindow);
    cx.run_until_parked();
    assert_eq!(games(cx).len(), 2);
    assert!(source.is_closed());
    assert!(tab.read_with(cx, |view, _| {
        !view.pointer_ready()
            && view
                .picture()
                .is_some_and(|held| std::ptr::eq(&*held.image, &*picture.image))
    }));
    let (slot, destination) = next_frame_request(&requests);
    destination
        .try_send(Surface::fitted(slot, Some(movie_stage())))
        .unwrap();
    cx.run_until_parked();
    assert!(tab.read_with(cx, |view, _| view.pointer_ready()));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn the_window_menu_moves_the_picked_tabs_until_none_would_stay(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let game = game_at(0.0, &["a", "b", "c"], cx).await;
    let last = row(game, 2, cx);
    let mut hand = Hand::over(game, cx);
    hand.click(last, Modifiers::command());
    hand.window.dispatch_action(MoveToNewWindow);
    hand.window.run_until_parked();
    let open = games(cx);
    assert_eq!(open.len(), 2);
    assert_eq!(names(open[0], cx), ["a", "c"]);
    assert_eq!(names(game, cx), ["b"]);

    game.update(cx, |_, window, _| window.activate_window())
        .unwrap();
    hand.window.dispatch_action(MoveToNewWindow);
    hand.window.run_until_parked();
    assert_eq!(games(cx).len(), 2, "its only tab already has a window");
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn redact_hides_names_when_moving_or_closing_a_tab(cx: &mut TestAppContext) {
    let folder = init_tool_windows(cx);
    let game = game_at(0.0, &["Canary Main", "Canary Alt"], cx).await;
    let setup = Home::Setup {
        id: crate::accounts::setups::SetupId::numbered(7),
        name: "Canary Setup".into(),
    };
    let mut shown = |redact| {
        cx.update(|cx| crate::settings::set_redact(redact, cx));
        game.update(cx, |client, _, cx| {
            client.active = 0;
            let tab = client.sessions[0].view.entity_id();
            [
                client.window_name(&Home::Shared, cx),
                client.window_name(&setup, cx),
                client.close_title(&[tab], cx).into(),
            ]
        })
        .unwrap()
    };
    assert_eq!(
        shown(true),
        ["Account 1 and 1 other tab", "Setup 1", "Close Account 1?"]
    );
    assert_eq!(
        shown(false),
        [
            "Canary Main and 1 other tab",
            "Canary Setup",
            "Close Canary Main?"
        ]
    );
    std::fs::remove_dir_all(folder).unwrap();
}

fn picked_client(folder: &Path, window: &mut Window, cx: &mut App) -> Entity<Client> {
    crate::accounts::install_from(folder, cx);
    crate::settings::init(folder.join("settings.json"), cx);
    bind_keys(cx);
    crate::windows::shortcuts::apply(cx);
    let client = Client::empty_for_tests(folder, cx);
    client.update(cx, |client, cx| {
        client.sidebar.open = true;
        for name in ["Artix", "Alt 1", "Alt 2", "Alt 3", "Alt 4"] {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            tab.update(cx, |tab, cx| {
                tab.adopt(&account(name), Queue::default(), cx)
            });
            client.hold(tab, window, cx);
        }
        let tab = |row: usize| client.sessions[row].view.entity_id();
        client.picked = [tab(1), tab(3)].into();
    });
    client
}

#[test]
fn snapshot_picked_tabs() {
    let folder = crate::test_support::scratch("client-picked-tabs");
    mira_ui::snapshot_with(
        "client-picked-tabs",
        size(px(620.0), px(360.0)),
        |window, cx| picked_client(&folder, window, cx),
        |cx, owner| {
            let at = point(px(80.0), px(38.0 + 46.0 * 1.5));
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Right,
                        position: at,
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
fn snapshot_picked_tabs_held_over_their_own_list() {
    let folder = crate::test_support::scratch("client-holds-tabs");
    mira_ui::snapshot_with(
        "client-holds-tabs",
        size(px(620.0), px(360.0)),
        |window, cx| picked_client(&folder, window, cx),
        |cx, owner| {
            let second = point(px(80.0), px(120.0));
            cx.update_window(owner, |_, window, cx| {
                let press = MouseDownEvent {
                    button: MouseButton::Left,
                    position: second,
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(gpui::PlatformInput::MouseDown(press), cx);
            })
            .unwrap();
            for at in [
                second + point(px(0.0), px(6.0)),
                point(px(130.0), px(190.0)),
            ] {
                hold_over(at)(cx, owner);
            }
        },
    );
}

fn hosting_client(
    folder: &Path,
    sidebar_open: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Client> {
    let client = picked_client(folder, window, cx);
    client.update(cx, |client, cx| {
        let picked = std::mem::take(&mut client.picked).len();
        let guests = Guests {
            sizes: vec![SLOT; picked].into(),
            grabbed: 0,
            grab: GRAB,
        };
        let moving = Moving {
            from: WindowHandle::new(window.window_handle().window_id()),
            tabs: Vec::new(),
            front: cx.entity_id(),
        };
        client.sidebar.open = sidebar_open;
        let visit = Visit { guests, moving };
        client.welcome(Some(visit), cx);
    });
    client
}

fn hold_over(
    at: gpui::Point<Pixels>,
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, owner| {
        for _ in 0..2 {
            cx.update_window(owner, |_, window, cx| {
                let event = gpui::MouseMoveEvent {
                    position: at,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::none(),
                };
                window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                window.refresh();
            })
            .unwrap();
            cx.run_until_parked();
        }
    }
}

struct Above {
    client: Entity<Client>,
    card: Entity<Card>,
    corner: gpui::Point<Pixels>,
}

impl Render for Above {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let room = Card::room(SLOT);
        let corner = Card::around(self.corner);
        let card = div()
            .absolute()
            .left(corner.x)
            .top(corner.y)
            .w(room.width)
            .h(room.height)
            .child(self.card.clone());
        div()
            .relative()
            .size_full()
            .child(self.client.clone())
            .child(card)
    }
}

#[test]
fn snapshot_tabs_held_over_another_sidebar() {
    for (name, sidebar_open) in [
        ("client-hosts-tabs", true),
        ("client-hosts-tabs-peek", false),
    ] {
        let folder = crate::test_support::scratch(name);
        let pointer = point(px(110.0), px(166.0));
        mira_ui::snapshot_with(
            name,
            size(px(620.0), px(420.0)),
            |window, cx| {
                let client = hosting_client(&folder, sidebar_open, window, cx);
                let card = held_card(2, cx);
                cx.new(|_| Above {
                    client,
                    card,
                    corner: pointer - GRAB,
                })
            },
            hold_over(pointer),
        );
    }
}

fn held_card(count: usize, cx: &mut App) -> Entity<Card> {
    use crate::{
        tabs::presence::{Login, Presence, ScriptState, Summary},
        windows::glance::Glance,
    };
    let running = ScriptState::test("Daily quests", ScriptPhase::Running, Some(Instant::now()));
    let summary = Summary::test(Login::Online, Some(running));
    cx.new(|cx| Card {
        row: TabRow {
            number: 1,
            view: cx.entity_id(),
            title: "Artix".into(),
            glance: Glance::of(&Presence::Open(summary), None, Instant::now()),
            unseen: false,
            hint: None,
        },
        count,
        slot: SLOT,
    })
}

struct Desk(Vec<Entity<Card>>);

impl Render for Desk {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Card::room(SLOT);
        let cards = self.0.iter().cloned();
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .bg(cx.theme().frame)
            .children(cards.map(|card| div().w(room.width).h(room.height).child(card)))
    }
}

#[test]
fn snapshot_held_tabs() {
    let room = Card::room(SLOT);
    let sheet = size(room.width * 2.0, room.height);
    mira_ui::snapshot("tabs-held", sheet, |_, cx| {
        let cards = [1, 3].map(|count| held_card(count, cx));
        cx.new(|_| Desk(cards.into()))
    });
}

#[test]
fn snapshot_a_hidden_sidebar_opening_over_the_game() {
    use mira_ui::motion::SETTLE;
    let folder = crate::test_support::scratch("client-peek-opens");
    let shown = std::rc::Rc::new(std::cell::RefCell::new(None));
    let client = shown.clone();
    let recording = mira_ui::record(
        "client-peek-opens",
        size(px(400.0), px(240.0)),
        SETTLE,
        move |window, cx| {
            let client = picked_client(&folder, window, cx);
            client.update(cx, |client, _| {
                client.picked.clear();
                client.sidebar.open = false;
            });
            *shown.borrow_mut() = Some(client.clone());
            client
        },
        |cx, _| {
            cx.run_until_parked();
            let client = client.borrow_mut().take().unwrap();
            cx.update(|cx| client.update(cx, |client, cx| client.welcome(None, cx)));
            cx.run_until_parked();
        },
    );
    let moving = recording.frames.iter().filter(|f| f.changed > 0).count();
    assert!(moving > 4, "the sidebar jumped open in {moving} frames");
}
