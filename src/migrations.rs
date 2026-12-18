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

#[cfg(any(test, feature = "storyboard"))]
mod stories;
#[cfg(any(test, feature = "storyboard"))]
pub(crate) use stories::board;

const TITLE: &str = "Updating Mira";

fn window_size() -> Size<Pixels> {
    size(px(440.0), px(220.0))
}

pub(crate) struct Counts {
    pub(crate) completed: usize,
    pub(crate) total: usize,
}

pub(crate) enum State {
    Working {
        step: SharedString,
        counts: Option<Counts>,
    },
    Failed {
        title: SharedString,
        message: SharedString,
        details: SharedString,
        can_continue: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Retry,
    Continue,
}

impl EventEmitter<Choice> for State {}

pub(crate) struct MigrationWindow {
    state: Entity<State>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

#[cfg(test)]
pub(crate) fn open(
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
                view.state = state.clone();
                cx.notify();
            }
        },
        move |_, cx| cx.new(|cx| MigrationWindow::new(initial, cx)),
        cx,
    )
}

#[cfg(test)]
pub(crate) fn close(cx: &mut App) {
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
            if let State::Failed { can_continue, .. } = state
                && (choice == Choice::Retry || *can_continue)
            {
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
                can_continue,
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
                            .aria_label(details.clone())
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
                            .when(*can_continue, |row| {
                                row.child(Button::new("continue", "Continue").on_click(
                                    cx.listener(|view, _, _, cx| view.choose(Choice::Continue, cx)),
                                ))
                            })
                            .child(retry),
                    )
            }
        }
    }
}

fn frame(window: &Window, cx: &App) -> gpui::Div {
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
}

impl Render for MigrationWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        frame(window, cx)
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
