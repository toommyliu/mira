use gpui::{
    AvailableSpace, Bounds, DispatchPhase, Div, Entity, Hitbox, HitboxBehavior,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, PathBuilder, Pixels, Point, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, point, px, size,
};
use mira_ui::Theme;

use crate::ruffle::stats::{GRAPH_SAMPLES, Report, Timing};

const GRAPH_WIDTH: f32 = 208.0;
const GRAPH_HEIGHT: f32 = 40.0;
const MARGIN: Pixels = px(8.0);
const FULL_AREA: Size<Pixels> = Size {
    width: px(640.0),
    height: px(360.0),
};

#[derive(Default)]
pub(super) struct Placement {
    offset: Option<Point<Pixels>>,
    grab: Option<Point<Pixels>>,
}

pub(super) fn overlay(
    report: Report,
    placement: &Placement,
    area: Bounds<Pixels>,
    this: Entity<super::PlayerView>,
    theme: &Theme,
) -> impl IntoElement + use<> {
    let position = placement
        .offset
        .map_or_else(|| area.top_right(), |offset| area.origin + offset);
    let mut panel = panel(report, area.size, theme).into_any_element();
    canvas(
        move |_, window, cx| {
            let size = panel.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            if size.width > area.size.width || size.height > area.size.height {
                return None;
            }
            let origin = clamp_position(position, size, area);
            panel.prepaint_at(origin, window, cx);
            let hitbox =
                window.insert_hitbox(Bounds::new(origin, size), HitboxBehavior::BlockMouse);
            Some((panel, hitbox))
        },
        move |_, visible, window, cx| {
            if let Some((mut panel, hitbox)) = visible {
                panel.paint(window, cx);
                paint_drag(this, hitbox, window);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn panel(report: Report, area: Size<Pixels>, theme: &Theme) -> Stateful<Div> {
    let typography = theme.typography;
    let face = div()
        .id("player-stats")
        .debug_selector(|| "player-stats".into())
        .role(gpui::Role::Group)
        .relative()
        .occlude()
        .cursor_move()
        .bg(theme.popover)
        .text_color(theme.foreground)
        .text_size(typography.mono)
        .line_height(typography.secondary_line)
        .font_family(theme.mono_family.clone())
        .font_features(mira_ui::theme::tabular());
    if area.width < FULL_AREA.width || area.height < FULL_AREA.height {
        let fps = report.game_fps.map_or_else(
            || format!("   - / {:.0} FPS", report.target_fps),
            |fps| format!("{fps:>4.1} / {:.0} FPS", report.target_fps),
        );
        return face
            .aria_label(format!("Player statistics. {fps}."))
            .aria_description("Movie FPS and target FPS. Drag to move.")
            .px(theme.space(1.5))
            .py(theme.space(0.5))
            .child(fps);
    }
    let fps = report.game_fps.map_or_else(
        || format!("FPS:        - / {:.0}", report.target_fps),
        |fps| format!("FPS:    {fps:>5.1} / {:.0}", report.target_fps),
    );
    let logic = format!("CPU tick: {}", timing(report.logic));
    let render = format!("CPU draw: {}", timing(report.render));
    let scale_ms = report
        .frames()
        .map(|frame| frame.logic_ms.max(frame.render_ms))
        .fold(4.0, f64::max);
    #[expect(
        clippy::disallowed_methods,
        reason = "the two graph series are fixed grays that no theme role names"
    )]
    let (logic_color, render_color) = (
        gpui::Hsla::from(gpui::rgb(if theme.dark_mode { 0xd4d4d4 } else { 0x404040 })),
        gpui::Hsla::from(gpui::rgb(0x737373)),
    );
    let (column_line, row_line, axis) = (theme.ring, theme.border, theme.muted_foreground);
    face
        .aria_label(format!("Player statistics. {fps}. {logic}. {render}."))
        .aria_description("Movie FPS and target FPS. CPU elapsed times are average, minimum, and maximum milliseconds per render. GPU execution is excluded. Drag to move.")
        .p(theme.space(2.0))
        .w(px(GRAPH_WIDTH + 16.0))
        .flex()
        .flex_col()
        .child(div().flex().justify_between().child("Metal").child(format!("[{}×{}]", report.width, report.height)))
        .child(fps)
        .child(div().text_color(logic_color).child(logic))
        .child(div().text_color(render_color).child(render))
        .child(
            div().relative().mt_1().w(px(GRAPH_WIDTH)).h(px(GRAPH_HEIGHT))
                .child(canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for x in 0..=8 {
                            window.paint_quad(fill(
                                Bounds::new(bounds.origin + point(px(x as f32 * (GRAPH_WIDTH - 1.0) / 8.0), px(0.0)), size(px(1.0), px(GRAPH_HEIGHT))),
                                column_line,
                            ));
                        }
                        for y in [0.0, GRAPH_HEIGHT / 2.0, GRAPH_HEIGHT - 1.0] {
                            window.paint_quad(fill(
                                Bounds::new(bounds.origin + point(px(0.0), px(y)), size(px(GRAPH_WIDTH), px(1.0))),
                                row_line,
                            ));
                        }
                        if report.frames().len() >= 2 {
                            for (color, render) in [(logic_color, false), (render_color, true)] {
                                let mut path = PathBuilder::stroke(px(1.0));
                                for (index, frame) in report.frames().enumerate() {
                                    let ms = if render { frame.render_ms } else { frame.logic_ms };
                                    let x = GRAPH_WIDTH - 1.0 - (report.frames().len() - 1 - index) as f32 * (GRAPH_WIDTH - 2.0) / (GRAPH_SAMPLES - 1) as f32;
                                    let y = GRAPH_HEIGHT - 1.0 - (ms / scale_ms) as f32 * (GRAPH_HEIGHT - 2.0);
                                    let position = bounds.origin + point(px(x), px(y));
                                    if index == 0 { path.move_to(position); } else { path.line_to(position); }
                                }
                                if let Ok(path) = path.build() { window.paint_path(path, color); }
                            }
                        }
                        for rect in [
                            Bounds::new(bounds.origin, size(px(1.0), px(GRAPH_HEIGHT))),
                            Bounds::new(bounds.origin + point(px(0.0), px(GRAPH_HEIGHT - 1.0)), size(px(GRAPH_WIDTH), px(1.0))),
                        ] {
                            window.paint_quad(fill(rect, axis));
                        }
                    },
                ).size_full())
                .child(div().absolute().top_0().left_1().text_size(px(9.0)).text_color(theme.muted_foreground).child(format!("{scale_ms:.0} ms"))),
        )
}

fn timing(timing: Option<Timing>) -> String {
    timing.map_or_else(
        || "   - [   -    -] ms".to_owned(),
        |timing| {
            format!(
                "{:>4.1} [{:>4.1} {:>4.1}] ms",
                timing.average_ms, timing.min_ms, timing.max_ms
            )
        },
    )
}

fn paint_drag(this: Entity<super::PlayerView>, hitbox: Hitbox, window: &mut Window) {
    let down = this.clone();
    let down_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture
            && event.button == MouseButton::Left
            && down_hitbox.is_hovered(window)
        {
            down.update(cx, |this, cx| {
                this.stats_placement.grab = Some(event.position - down_hitbox.origin);
                window.capture_pointer(down_hitbox.id);
                cx.stop_propagation();
            });
        }
    });
    let moving = this.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        moving.update(cx, |this, cx| {
            let Some(grab) = this.stats_placement.grab else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                let area = this.player_bounds;
                let origin = clamp_position(event.position - grab, hitbox.bounds.size, area);
                this.stats_placement.offset = Some(origin - area.origin);
                cx.stop_propagation();
                cx.notify();
            } else {
                this.stats_placement.grab = None;
                window.release_pointer();
            }
        });
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
            this.update(cx, |this, cx| {
                if this.stats_placement.grab.take().is_some() {
                    cx.stop_propagation();
                }
            });
        }
    });
}

fn clamp_position(
    origin: Point<Pixels>,
    panel: Size<Pixels>,
    area: Bounds<Pixels>,
) -> Point<Pixels> {
    let fit = |at: Pixels, start: Pixels, remaining: Pixels| {
        let room = remaining.max(Pixels::ZERO);
        let inset = MARGIN.min(room / 2.0);
        at.clamp(start + inset, start + room - inset)
    };
    point(
        fit(origin.x, area.left(), area.size.width - panel.width),
        fit(origin.y, area.top(), area.size.height - panel.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, Render};
    use mira_ui::ActiveTheme as _;

    struct Tile(Report);

    impl Render for Tile {
        #[expect(
            clippy::disallowed_methods,
            reason = "black stands in for the game under the panel"
        )]
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .bg(gpui::black())
                .flex()
                .justify_end()
                .p(MARGIN)
                .child(div().child(panel(self.0, window.viewport_size(), cx.theme())))
        }
    }

    fn snapshot_tile(name: &str, area: Size<Pixels>) {
        let report = Report::sample();
        mira_ui::snapshot(name, area, move |_, cx| cx.new(|_| Tile(report)));
    }

    #[test]
    fn snapshot_stats_in_a_large_player() {
        snapshot_tile("player-stats", size(px(960.0), px(550.0)));
    }

    #[test]
    fn snapshot_stats_in_a_grid_tile() {
        snapshot_tile("player-stats-grid-tile", size(px(460.0), px(264.0)));
    }

    #[gpui::test]
    fn a_dragged_panel_stays_in_its_tile_after_resizing(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let full = size(px(960.0), px(550.0));
        let (player, cx) = cx.add_window_view(|window, cx| {
            let mut player = super::super::PlayerView::detached(window, cx);
            player.tiled = true;
            player.selected = true;
            player.player_bounds = Bounds::new(Point::default(), full);
            player.stats = Some(Report::sample());
            player
        });
        cx.simulate_resize(full);
        cx.run_until_parked();
        let drag = |end, cx: &mut gpui::VisualTestContext| {
            let start = cx.debug_bounds("player-stats").unwrap().center();
            cx.simulate_mouse_move(start, None, Default::default());
            cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
            cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
            cx.run_until_parked();
        };
        drag(point(px(840.0), px(510.0)), cx);
        assert!(cx.debug_bounds("player-stats").unwrap().top() > px(275.0));
        let resize = |area, cx: &mut gpui::VisualTestContext| {
            player.update(cx, |player, cx| {
                player.player_bounds = area;
                cx.notify();
            });
            cx.run_until_parked();
        };
        let tile = Bounds::new(point(px(40.0), px(32.0)), size(px(460.0), px(264.0)));
        resize(tile, cx);
        let bounds = cx.debug_bounds("player-stats").unwrap();
        assert!(
            tile.contains(&bounds.origin) && tile.contains(&bounds.bottom_right()),
            "{bounds:?} outside {tile:?}"
        );
        drag(tile.center(), cx);
        let moved = Bounds::new(point(px(500.0), px(264.0)), tile.size);
        resize(moved, cx);
        assert_eq!(
            cx.debug_bounds("player-stats").unwrap().center(),
            moved.center()
        );

        resize(Bounds::new(tile.origin, size(px(60.0), px(64.0))), cx);
        assert!(cx.debug_bounds("player-stats").is_none());
        resize(Bounds::new(tile.origin, bounds.size), cx);
        assert_eq!(cx.debug_bounds("player-stats").unwrap().origin, tile.origin);
    }

    #[test]
    fn dragging_keeps_the_panel_inside_the_player() {
        let panel = size(px(224.0), px(120.0));
        let player = Bounds::new(point(px(0.0), px(34.0)), size(px(960.0), px(550.0)));
        assert_eq!(
            clamp_position(point(px(100.0), px(200.0)), panel, player),
            point(px(100.0), px(200.0))
        );
        assert_eq!(
            clamp_position(point(px(-500.0), px(-500.0)), panel, player),
            point(px(8.0), px(42.0))
        );
        assert_eq!(
            clamp_position(point(px(1500.0), px(1500.0)), panel, player),
            point(px(728.0), px(456.0))
        );
    }
}
