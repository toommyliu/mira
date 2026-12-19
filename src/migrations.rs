use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, Size, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone, h_flex, nav,
    primitives::{Alert, Button, Scrollbar, SegmentedProgress, Spinner, button::Variant},
    theme::tabular,
    v_flex,
};

use crate::ruffle_view::{CloseSession, bar_title, drag_area, window_bar};

mod startup;
pub(crate) use startup::{reopen, start};

const TITLE: &str = "Updating Mira";

fn window_size() -> Size<Pixels> {
    size(px(440.0), px(220.0))
}

struct Counts {
    completed: usize,
    total: usize,
}

enum State {
    Working {
        step: SharedString,
        counts: Option<Counts>,
    },
    Failed {
        title: SharedString,
        message: SharedString,
        details: SharedString,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Retry,
    Continue,
}

impl EventEmitter<Choice> for State {}

struct MigrationWindow {
    state: Entity<State>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

fn open(
    state: &Entity<State>,
    cx: &mut App,
) -> gpui::Task<Option<gpui::WindowHandle<MigrationWindow>>> {
    use crate::single_window::{self, Spec};

    let initial = state.clone();
    single_window::open(
        Spec {
            name: "the migration window",
            title: TITLE,
            size: window_size(),
            min_size: window_size(),
            root: |view: &MigrationWindow| &view.focus,
        },
        |view, _, cx| {
            if view.state != *state {
                view.scroll = ScrollHandle::new();
                view.state = state.clone();
                cx.notify();
            }
        },
        move |_, cx| cx.new(|cx| MigrationWindow::new(initial, cx)),
        cx,
    )
}

fn close(cx: &mut App) {
    crate::single_window::when_open::<MigrationWindow>(cx, |handle, cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    });
}

impl MigrationWindow {
    fn new(state: Entity<State>, cx: &mut Context<Self>) -> Self {
        Self {
            state,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn choose(&self, choice: Choice, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            if let State::Failed { .. } = state {
                self.scroll.set_offset(gpui::Point::default());
                cx.emit(choice);
            }
        });
    }

    fn body(&self, theme: &Theme, cx: &Context<Self>) -> gpui::Div {
        let body = v_flex()
            .flex_1()
            .min_h_0()
            .p(theme.space(4.0))
            .gap(theme.space(3.0));

        match self.state.read(cx) {
            State::Working { step, counts } => {
                let row = h_flex()
                    .gap(theme.space(2.0))
                    .when(counts.is_none(), |row| {
                        row.child(Spinner::new("working").label(step.clone()))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_title(theme.typography)
                            .child(step.clone()),
                    );
                let body = body.justify_center();
                if let Some(Counts { completed, total }) = counts {
                    let count = format!("{completed} of {total}");
                    let label = format!("{step}, {count}");
                    body.child(
                        row.child(
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .font_features(tabular())
                                .child(count),
                        ),
                    )
                    .child(
                        SegmentedProgress::new("migration-progress", label, *total)
                            .part(*completed, Tone::Success),
                    )
                } else {
                    body.child(row)
                }
            }
            State::Failed {
                title,
                message,
                details,
            } => {
                let copy = details.clone();
                let copy_details = Button::new("copy-details", "Copy details")
                    .variant(Variant::Ghost)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                    });
                let retry = Button::new("retry", "Retry")
                    .variant(Variant::Primary)
                    .on_click(cx.listener(|view, _, _, cx| view.choose(Choice::Retry, cx)));
                let error = v_flex()
                    .id("failure")
                    .pr(Scrollbar::GUTTER)
                    .flex_1()
                    .min_h_0()
                    .gap(theme.space(2.0))
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(
                        Alert::new("storage-error", Tone::Danger, title.clone())
                            .body(message.clone()),
                    )
                    .child(
                        div()
                            .id("migration-details")
                            .role(gpui::Role::Label)
                            .aria_value(details.clone())
                            .text_caption(theme.typography)
                            .font_family(theme.mono_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(details.clone()),
                    );
                body.gap(theme.space(2.0))
                    .child(
                        v_flex().relative().flex_1().min_h_0().child(error).child(
                            Scrollbar::new("error-scroll", self.scroll.clone()).persistent(),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(theme.space(2.0))
                            .child(copy_details)
                            .child(div().flex_1())
                            .child(Button::new("continue", "Continue").on_click(
                                cx.listener(|view, _, _, cx| view.choose(Choice::Continue, cx)),
                            ))
                            .child(retry),
                    )
            }
        }
    }
}

impl Render for MigrationWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .window_surface(cx.theme())
            .key_context(FOCUS_SCOPE)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .child(nav::pointer_probe())
            .child(crate::quit::Overlay)
            .child(
                window_bar(window, cx)
                    .child(bar_title(TITLE, cx))
                    .child(drag_area().flex_1()),
            )
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if view.focus.is_focused(window)
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && event.keystroke.key == "enter"
                {
                    view.choose(Choice::Retry, cx);
                } else if matches!(view.state.read(cx), State::Failed { .. })
                    && let Some(step) = nav::Step::from_key(event, nav::Axis::Vertical)
                {
                    let mut offset = view.scroll.offset();
                    let end = -view.scroll.max_offset().y;
                    let page = view.scroll.bounds().size.height;
                    let line = window.line_height();
                    offset.y = match step {
                        nav::Step::First => px(0.0),
                        nav::Step::Last => end,
                        nav::Step::Prev => offset.y + line,
                        nav::Step::Next => offset.y - line,
                        nav::Step::PageUp => offset.y + page,
                        nav::Step::PageDown => offset.y - page,
                    }
                    .clamp(end, px(0.0));
                    view.scroll.set_offset(offset);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.body(cx.theme(), cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn press(cx: &mut VisualTestContext, keys: &'static str) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            cx.run_until_parked();
        }
    }

    fn screen(cx: &mut VisualTestContext) -> String {
        cx.run_until_parked();
        cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap()
    }

    fn progress(completed: usize) -> State {
        State::Working {
            step: "Updating saved script inputs".into(),
            counts: Some(Counts {
                completed,
                total: 24,
            }),
        }
    }

    fn failure() -> State {
        State::Failed {
            title: "Saved script inputs unavailable".into(),
            message: "Schedules are paused.".into(),
            details: "Permission denied\nSource: script-inputs.json\nDestination: inputs/hunt.json\nTry again after granting access.".into(),
        }
    }

    #[gpui::test]
    async fn reopening_shows_current_progress_and_routes_choices_to_the_new_state(
        cx: &mut TestAppContext,
    ) {
        cx.update(mira_ui::init);
        let state = cx.new(|_| progress(17));
        let mut previous = cx.events(&state);
        let first = cx.update(|cx| open(&state, cx)).await.unwrap();
        let mut window = VisualTestContext::from_window(first.into(), cx);
        window.simulate_accessibility_activation();
        let working = screen(&mut window);
        assert!(working.contains("Updating saved script inputs, 17 of 24"));
        assert!(!working.contains("Continue"));
        press(&mut window, "enter");
        assert!(previous.try_recv().is_err());
        window.dispatch_action(CloseSession);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        state.write(cx, progress(19));
        let second = cx.update(|cx| open(&state, cx)).await.unwrap();
        let mut window = VisualTestContext::from_window(second.into(), cx);
        window.simulate_accessibility_activation();
        window.update(|window, _| window.activate_window());
        assert!(screen(&mut window).contains("19 of 24"));
        let replacement = cx.new(|_| failure());
        let mut choices = cx.events(&replacement);
        let reused = cx.update(|cx| open(&replacement, cx)).await.unwrap();
        assert_eq!(second.window_id(), reused.window_id());
        assert!(screen(&mut window).contains("Continue"));
        press(&mut window, "tab tab space");
        assert_eq!(choices.try_recv(), Ok(Choice::Continue));
        assert!(choices.try_recv().is_err());
        assert!(previous.try_recv().is_err());
        cx.update(close);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn retry_scrolls_the_error_details_back_to_the_top(cx: &mut TestAppContext) {
        cx.update(mira_ui::init);
        let state = cx.new(|_| failure());
        let mut choices = cx.events(&state);
        let (view, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let view = MigrationWindow::new(state, cx);
            window.focus(&view.focus, cx);
            view
        });
        cx.simulate_resize(window_size());
        cx.simulate_accessibility_activation();
        let tree: serde_json::Value = serde_json::from_str(&screen(cx)).unwrap();
        assert!(tree["nodes"].as_object().unwrap().values().any(|node| {
            node["aria"]["value"]
                .as_str()
                .is_some_and(|value| value.starts_with("Permission denied"))
        }));
        let scroll = view.read_with(cx, |view, _| view.scroll.clone());
        assert!(scroll.max_offset().y > px(0.0));
        let thumb = cx.debug_bounds("scrollbar-thumb").unwrap();
        assert!(thumb.top() >= scroll.bounds().top());
        assert!(thumb.bottom() <= scroll.bounds().bottom());
        press(cx, "pagedown");
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        press(cx, "home");
        assert_eq!(scroll.offset().y, px(0.0));
        press(cx, "end enter");
        assert_eq!(choices.try_recv(), Ok(Choice::Retry));
        assert_eq!(scroll.offset().y, px(0.0));
    }
}
