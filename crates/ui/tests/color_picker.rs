use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, FocusHandle, Hsla, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div, point,
    px,
};
use mira_ui::{
    FOCUS_SCOPE,
    primitives::ColorPicker,
    theme::{parse_hex, to_hex},
};

struct Background {
    focus: FocusHandle,
    saved: Rc<Cell<Option<Hsla>>>,
}

impl Render for Background {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let saved = self.saved.clone();
        let color = saved.get().unwrap_or_else(|| parse_hex("#181818").unwrap());
        div()
            .size_full()
            .key_context(FOCUS_SCOPE)
            .track_focus(&self.focus)
            .child(
                ColorPicker::new("background", "Background", color).on_change(move |next, _, _| {
                    saved.set(Some(parse_hex(&to_hex(next)).unwrap()))
                }),
            )
    }
}

fn open(cx: &mut TestAppContext) -> (Rc<Cell<Option<Hsla>>>, &mut VisualTestContext) {
    cx.update(mira_ui::init);
    let saved = Rc::new(Cell::new(None));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.activate_window();
        window.focus(&focus, cx);
        Background {
            focus,
            saved: saved.clone(),
        }
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    (saved, cx)
}

#[gpui::test]
fn arrow_steps_accumulate_when_the_parent_saves_hex_colors(cx: &mut TestAppContext) {
    let (saved, cx) = open(cx);
    for _ in 0..20 {
        cx.simulate_keystrokes("right");
    }
    assert_eq!(to_hex(saved.get().unwrap()), "#181313");
}

#[gpui::test]
fn escape_during_a_drag_prevents_a_commit_on_release_or_reopen(cx: &mut TestAppContext) {
    let (saved, cx) = open(cx);
    let square = cx.debug_bounds("popover-panel").unwrap().center();
    cx.simulate_mouse_down(square, MouseButton::Left, Modifiers::none());
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(square, MouseButton::Left, Modifiers::none());
    assert!(cx.debug_bounds("popover-panel").is_none());
    cx.simulate_click(point(px(12.), px(12.)), Modifiers::none());
    assert!(cx.debug_bounds("popover-panel").is_some());
    assert!(saved.get().is_none());
}
