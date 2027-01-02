use std::sync::{Arc, LazyLock};

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Image,
    ImageFormat, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels,
    Render, Role, SharedString, Size, StatefulInteractiveElement as _, Styled as _, Window, div,
    img, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone, h_flex, nav,
    primitives::{Button, Icon, SegmentedProgress, Spinner, button::Variant},
    v_flex,
};

use super::{
    CloseSession, drag_area,
    single_window::{self, Spec},
};

use crate::script_inputs::ScriptInputStore;

static APP_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../assets/icon.png").to_vec(),
    ))
});

fn window_size() -> Size<Pixels> {
    size(px(360.0), px(232.0))
}

// Keep determinate progress available for future startup migrations. The snapshot
// exercises it between migrations, when retries only need the spinner.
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

struct StartupWindow {
    state: Entity<State>,
    focus: FocusHandle,
}

fn open(
    state: &Entity<State>,
    cx: &mut App,
) -> gpui::Task<Option<gpui::WindowHandle<StartupWindow>>> {
    let initial = state.clone();
    single_window::open(
        Spec {
            name: "the startup window",
            title: "Mira",
            size: window_size(),
            min_size: window_size(),
            root: |view: &StartupWindow| &view.focus,
        },
        |view, _, cx| {
            if view.state != *state {
                view.state = state.clone();
                cx.notify();
            }
        },
        move |_, cx| cx.new(|cx| StartupWindow::new(initial, cx)),
        cx,
    )
}

fn close(cx: &mut App) {
    single_window::when_open::<StartupWindow>(cx, |handle, cx| {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    });
}

fn mark() -> gpui::Img {
    img(APP_ICON.clone()).size(px(64.0))
}

impl StartupWindow {
    fn new(state: Entity<State>, cx: &mut Context<Self>) -> Self {
        Self {
            state,
            focus: cx.focus_handle(),
        }
    }

    fn choose(&self, choice: Choice, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            if let State::Failed { .. } = state {
                cx.emit(choice);
            }
        });
    }

    fn content(&self, theme: &Theme, cx: &Context<Self>) -> gpui::Div {
        let column = v_flex().items_center().text_center();
        let heading = |title: SharedString| {
            div()
                .mt(theme.space(3.0))
                .text_heading(theme.typography)
                .child(title)
        };
        match self.state.read(cx) {
            State::Working { step, counts } => {
                let indicator = h_flex()
                    .mt(theme.space(3.0))
                    .w(px(156.0))
                    .h(px(16.0))
                    .justify_center();
                let indicator = match counts {
                    Some(Counts { completed, total }) => indicator.child(
                        SegmentedProgress::new(
                            "startup-progress",
                            format!("{step}, {completed} of {total}"),
                            *total,
                        )
                        .part(*completed, Tone::Success),
                    ),
                    None => indicator.child(Spinner::new("working").label(step.clone())),
                };
                column
                    .child(mark())
                    .child(heading(step.clone()))
                    .child(indicator)
            }
            State::Failed { title, message, .. } => column
                .child(mark())
                .child(
                    v_flex()
                        .id("failure")
                        .role(Role::Alert)
                        .aria_label(title.clone())
                        .aria_description(message.clone())
                        .items_center()
                        .child(heading(title.clone()))
                        .child(
                            div()
                                .mt(theme.space(1.0))
                                .text_color(theme.muted_foreground)
                                .child(message.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .mt(theme.space(4.0))
                        .gap(theme.space(2.0))
                        .child(Button::new("continue", "Continue").on_click(
                            cx.listener(|view, _, _, cx| view.choose(Choice::Continue, cx)),
                        ))
                        .child(
                            Button::new("retry", "Try again")
                                .variant(Variant::Primary)
                                .when_some(crate::schedules::missed_runs(cx), Button::tooltip)
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.choose(Choice::Retry, cx)),
                                ),
                        ),
                ),
        }
    }
}

impl Render for StartupWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let details = match self.state.read(cx) {
            State::Failed { details, .. } => Some(details.clone()),
            State::Working { .. } => None,
        };
        div()
            .relative()
            .size_full()
            .window_surface(theme)
            .key_context(FOCUS_SCOPE)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if view.focus.is_focused(window)
                    && !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && event.keystroke.key == "enter"
                {
                    view.choose(Choice::Retry, cx);
                }
            }))
            .child(nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(theme.layout.chrome)
                    .pr(theme.space(2.0))
                    .child(drag_area().flex_1())
                    .when_some(details, |bar, details| {
                        bar.child(
                            Button::icon("copy-details", Icon::Copy, "Copy details").on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        details.to_string(),
                                    ));
                                },
                            ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .px(theme.space(6.0))
                    .child(self.content(theme, cx)),
            )
    }
}

fn failure(details: String) -> State {
    State::Failed {
        title: "Can't open saved script inputs".into(),
        message: "Schedules are paused until saved inputs load.".into(),
        details: details.into(),
    }
}

pub(crate) fn show_failure(details: String, cx: &mut App) {
    let state = cx.new(|cx| {
        cx.observe_global::<ScriptInputStore>(|state, cx| {
            let store = cx.global::<ScriptInputStore>();
            *state = if store.recovering() {
                State::Working {
                    step: "Loading saved inputs…".into(),
                    counts: None,
                }
            } else if let Some(details) = store.open_error_details() {
                failure(details)
            } else {
                return close(cx);
            };
            cx.notify();
        })
        .detach();
        failure(details)
    });
    cx.subscribe(&state, |_, choice, cx| match choice {
        Choice::Continue => cx.defer(close),
        Choice::Retry => ScriptInputStore::retry(cx),
    })
    .detach();
    open(&state, cx).detach();
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_support::{press, screen};

    fn progress(completed: usize) -> State {
        State::Working {
            step: "Restoring your saved inputs".into(),
            counts: Some(Counts {
                completed,
                total: 24,
            }),
        }
    }

    const DETAILS: &str = "Permission denied\nFolder: /Users/example/Mira/inputs";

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
        assert!(working.contains("Restoring your saved inputs, 17 of 24"));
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
        let replacement = cx.new(|_| failure(DETAILS.into()));
        let mut choices = cx.events(&replacement);
        let reused = cx.update(|cx| open(&replacement, cx)).await.unwrap();
        assert_eq!(second.window_id(), reused.window_id());
        let failed = screen(&mut window);
        assert!(failed.contains("Continue"));
        assert!(failed.contains("Can't open saved script inputs"));
        assert!(failed.contains("Schedules are paused until saved inputs load."));
        press(&mut window, "tab tab space");
        assert_eq!(choices.try_recv(), Ok(Choice::Continue));
        assert!(choices.try_recv().is_err());
        assert!(previous.try_recv().is_err());
        cx.update(close);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn enter_retries_and_the_copy_button_copies_the_full_details(cx: &mut TestAppContext) {
        cx.update(mira_ui::init);
        let state = cx.new(|_| failure(DETAILS.into()));
        let mut choices = cx.events(&state);
        let (_, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let view = StartupWindow::new(state, cx);
            window.focus(&view.focus, cx);
            view
        });
        cx.simulate_resize(window_size());
        press(cx, "enter");
        assert_eq!(choices.try_recv(), Ok(Choice::Retry));
        press(cx, "tab space");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(DETAILS.into())
        );
        assert!(choices.try_recv().is_err());
    }

    #[test]
    fn snapshot_startup_inputs() {
        mira_ui::snapshot("startup-inputs-unavailable", window_size(), |_, cx| {
            let state = cx.new(|_| failure(DETAILS.into()));
            cx.new(|cx| StartupWindow::new(state, cx))
        });
        mira_ui::snapshot("startup-progress", window_size(), |_, cx| {
            let state = cx.new(|_| progress(17));
            cx.new(|cx| StartupWindow::new(state, cx))
        });
    }
}
