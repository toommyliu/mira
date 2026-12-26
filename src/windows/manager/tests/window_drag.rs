use gpui::point;

use super::*;
use crate::windows::window_drag::starts_at;

const TOP_ROW: gpui::Pixels = px(38.0);
const CONTROLS: [&str; 6] = [
    "manager-toggle",
    "manager-search",
    "back-link",
    "account-tools",
    "overview-actions",
    "filter-NeedsYou",
];

#[gpui::test]
fn only_the_blank_parts_of_the_top_row_move_the_window(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("window-drag", None, cx);
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    let daily = Scope::Setup(cx.read(|cx| id_of("Daily", cx)));
    let mut pressed = HashSet::new();
    for sidebar in [true, false] {
        cx.update(|_, cx| crate::settings::set_manager_sidebar(sidebar, cx));
        for page in [Some(Scope::All), Some(daily), None] {
            manager.update(cx, |manager, cx| match page {
                Some(scope) => manager.open_scope(scope, cx),
                None => manager.open_page(id("main"), cx),
            });
            cx.run_until_parked();
            for x in (5..1000).step_by(45) {
                let x = px(x as f32);
                assert!(starts_at(point(x, px(1.0)), cx), "{x}, sidebar {sidebar}");
                let below = point(x, TOP_ROW + px(1.0));
                assert!(!starts_at(below, cx), "{x}, sidebar {sidebar}");
            }
            for control in CONTROLS {
                let Some(bounds) = cx.debug_bounds(control) else {
                    continue;
                };
                if bounds.center().y < TOP_ROW {
                    assert!(!starts_at(bounds.center(), cx), "{control}");
                    pressed.insert(control);
                }
            }
        }
    }
    assert_eq!(pressed, CONTROLS.into());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_space_left_by_hidden_buttons_moves_the_window(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("window-drag-picking", Some("Daily"), cx);
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    cx.run_until_parked();
    let left = |cx: &mut gpui::VisualTestContext| {
        let actions = cx.debug_bounds("overview-actions").unwrap();
        point(actions.left() + px(5.0), actions.center().y)
    };
    let edge = left(cx);
    assert!(!starts_at(edge, cx));
    manager.update(cx, |manager, cx| manager.select_shown(cx));
    cx.run_until_parked();
    assert_eq!(left(cx), edge);
    assert!(starts_at(edge, cx));
    std::fs::remove_dir_all(dir).unwrap();
}
