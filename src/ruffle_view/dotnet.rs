use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _,
};
use mira_ui::{
    ActiveTheme as _, Tone, h_flex,
    primitives::{Alert, Button, Spinner, Toast, ToastId, Toaster, button::Size},
    theme::tabular,
};
use tokio::sync::watch;

use crate::scripting::{self, RuntimeState};

const CHECK_DELAY: Duration = Duration::from_millis(150);
const FAILED: &str = "Couldn’t set up .NET for C# scripts";

pub(super) struct Runtime(pub(super) Entity<Setup>);

impl Global for Runtime {}

pub(super) fn init(cx: &mut App) {
    if let Some(progress) = scripting::skua_runtime_progress() {
        let setup = cx.new(|cx| Setup::watch(progress, cx));
        cx.set_global(Runtime(setup));
    }
}

#[derive(PartialEq)]
enum Status {
    Hidden,
    Working(&'static str, Option<SharedString>),
    Failed {
        reason: SharedString,
        dismissed: Rc<Cell<bool>>,
    },
}

impl From<RuntimeState> for Status {
    fn from(state: RuntimeState) -> Self {
        match state {
            RuntimeState::Idle | RuntimeState::Ready => Self::Hidden,
            RuntimeState::Checking => Self::Working("Checking .NET for C# scripts…", None),
            RuntimeState::Downloading { received, total } => {
                let amount = format!(
                    "{:.1} of {:.1} MB · {}%",
                    received as f64 / 1e6,
                    total as f64 / 1e6,
                    received.saturating_mul(100) / total.max(1)
                );
                Self::Working("Downloading .NET for C# scripts", Some(amount.into()))
            }
            RuntimeState::Verifying => Self::Working("Verifying .NET for C# scripts…", None),
            RuntimeState::Extracting => Self::Working("Installing .NET for C# scripts…", None),
            RuntimeState::Failed(reason) => Self::Failed {
                reason: reason.into(),
                dismissed: Rc::default(),
            },
        }
    }
}

pub(super) struct Setup {
    status: Status,
    retry_until: Option<Instant>,
    _watch: Task<()>,
    #[cfg(any(test, feature = "storyboard"))]
    demo: Option<Demo>,
}

impl Setup {
    pub(super) fn current(cx: &App) -> Option<Entity<Self>> {
        Some(cx.try_global::<Runtime>()?.0.clone())
    }

    pub(super) fn watch(
        mut progress: watch::Receiver<RuntimeState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = progress.borrow_and_update().clone();
        let status = if initial == RuntimeState::Checking {
            progress.mark_changed();
            Status::Hidden
        } else {
            Status::from(initial)
        };
        let task = cx.spawn(async move |this, cx| {
            while progress.changed().await.is_ok() {
                let mut state = progress.borrow_and_update().clone();
                let delay = match state {
                    RuntimeState::Checking => Some(CHECK_DELAY),
                    RuntimeState::Failed(_) => this
                        .read_with(cx, |setup, cx| {
                            setup
                                .retry_until?
                                .checked_duration_since(cx.background_executor().now())
                        })
                        .unwrap_or(None),
                    _ => None,
                };
                if let Some(delay) = delay {
                    cx.background_executor().timer(delay).await;
                    state = progress.borrow_and_update().clone();
                }
                let status = Status::from(state);
                let _ = this.update(cx, |setup, cx| {
                    if setup.status != status || matches!(status, Status::Failed { .. }) {
                        setup.status = status;
                        cx.notify();
                    }
                });
            }
        });
        Self {
            status,
            retry_until: None,
            _watch: task,
            #[cfg(any(test, feature = "storyboard"))]
            demo: None,
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Failed { .. }) {
            return;
        }
        self.status = Status::from(RuntimeState::Checking);
        self.retry_until = Some(cx.background_executor().now() + CHECK_DELAY);
        cx.notify();
        #[cfg(any(test, feature = "storyboard"))]
        if let Some(demo) = &mut self.demo {
            demo.play(cx);
            return;
        }
        cx.background_spawn(async {
            scripting::retry_skua_runtime();
        })
        .detach();
    }

    fn toast(setup: &Entity<Self>, cx: &App) -> Option<Toast> {
        match &setup.read(cx).status {
            Status::Hidden => None,
            Status::Working(label, amount) => {
                let toast = Toast::new(*label).loading();
                Some(match amount {
                    Some(amount) => toast.body(amount.clone()),
                    None => toast,
                })
            }
            Status::Failed { reason, dismissed } => {
                if dismissed.get() {
                    return None;
                }
                let dismissed = dismissed.clone();
                let setup = setup.clone();
                Some(
                    Toast::new(FAILED)
                        .body(reason.clone())
                        .tone(Tone::Danger)
                        .on_dismiss(move |_, _| dismissed.set(true))
                        .action("Retry", move |_, cx| setup.update(cx, Setup::retry)),
                )
            }
        }
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let row = div().flex_none().px(theme.space(3.0)).pt(theme.space(2.0));
        match &self.status {
            #[cfg(any(test, feature = "storyboard"))]
            Status::Hidden if self.demo.is_some() => row.child(
                h_flex()
                    .gap(theme.space(2.0))
                    .child(
                        div()
                            .id("runtime-complete")
                            .role(Role::Status)
                            .aria_label("Setup complete")
                            .child("Setup complete"),
                    )
                    .child(
                        Button::new("replay-dotnet", "Replay")
                            .size(Size::Small)
                            .on_click(cx.listener(|setup, _, _, cx| {
                                if let Some(demo) = &mut setup.demo {
                                    demo.replay(cx);
                                }
                            })),
                    ),
            ),
            Status::Hidden => div(),
            Status::Failed { reason, .. } => row.child(
                Alert::new("runtime-failed", Tone::Danger, FAILED)
                    .body(reason.clone())
                    .action(
                        Button::new("retry-dotnet", "Retry")
                            .size(Size::Small)
                            .tooltip("Retry .NET setup without running a script")
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
            ),
            Status::Working(label, amount) => row.child(
                h_flex()
                    .id("runtime-progress")
                    .role(Role::Status)
                    .aria_label(*label)
                    .gap(theme.space(2.0))
                    .child(Spinner::new("dotnet"))
                    .child(*label)
                    .when_some(amount.clone(), |row, amount| {
                        row.aria_description(amount.clone()).child(
                            div()
                                .font_features(tabular())
                                .text_color(theme.muted_foreground)
                                .child(amount),
                        )
                    }),
            ),
        }
    }
}

pub(super) struct Notice {
    shown: Option<(Entity<Toaster>, ToastId)>,
    _subscriptions: [gpui::Subscription; 2],
}

impl Notice {
    #[cfg(test)]
    pub(super) fn measure(cx: &mut gpui::HeadlessAppContext, window: gpui::AnyWindowHandle) {
        cx.run_until_parked();
        cx.update_window(window, |_, window, _| {
            assert!(window.is_window_active());
            window.refresh();
        })
        .unwrap();
        cx.run_until_parked();
    }

    pub(super) fn watch<T: 'static>(
        window: &mut Window,
        cx: &mut Context<T>,
        slot: fn(&mut T) -> &mut Option<Self>,
    ) -> Option<Self> {
        let setup = Setup::current(cx)?;
        let host = cx.weak_entity();
        let changes = window.observe(&setup, cx, move |setup, window, cx| {
            let _ = host.update(cx, |host, cx| {
                if let Some(notice) = slot(host) {
                    notice.refresh(&setup, window, cx);
                }
            });
        });
        let activation = cx.observe_window_activation(window, {
            let setup = setup.clone();
            move |host, window, cx| {
                if let Some(notice) = slot(host) {
                    notice.refresh(&setup, window, cx);
                }
            }
        });
        let mut notice = Self {
            shown: None,
            _subscriptions: [changes, activation],
        };
        notice.refresh(&setup, window, cx);
        Some(notice)
    }

    fn refresh<T: 'static>(
        &mut self,
        setup: &Entity<Setup>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        if window.is_window_active()
            && let Some(toast) = Setup::toast(setup, cx)
        {
            if let Some((stack, id)) = &mut self.shown {
                *id = Toaster::replace(stack, *id, toast, cx);
            } else {
                let stack = Toaster::new(window, cx);
                let id = Toaster::push(&stack, toast, cx);
                self.shown = Some((stack, id));
                cx.notify();
            }
        } else if let Some((stack, id)) = self.shown.take() {
            Toaster::close(&stack, id, window, cx);
            cx.notify();
        }
    }

    pub(super) fn layer(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let (stack, _) = self.shown.as_ref()?;
        window.is_window_active().then(|| {
            div()
                .absolute()
                .inset_0()
                .font_features(tabular())
                .child(Toaster::layer(stack, window, cx))
                .into_any_element()
        })
    }
}

#[cfg(any(test, feature = "storyboard"))]
struct Demo {
    failed: bool,
    progress: watch::Sender<RuntimeState>,
    playback: Option<Task<()>>,
}

#[cfg(any(test, feature = "storyboard"))]
impl Demo {
    fn replay(&mut self, cx: &App) {
        if self.failed {
            self.progress.send_replace(RuntimeState::Failed(
                "Couldn’t download .NET from GitHub. Check your connection: HTTP status server error (503 Service Unavailable)".into(),
            ));
        } else {
            self.play(cx);
        }
    }

    fn play(&mut self, cx: &App) {
        let progress = self.progress.clone();
        let download = |received| RuntimeState::Downloading {
            received,
            total: 33_000_000,
        };
        progress.send_replace(download(11_000_000));
        self.playback = Some(cx.spawn(async move |cx| {
            for received in 12..=33 {
                cx.background_executor()
                    .timer(Duration::from_millis(140))
                    .await;
                progress.send_replace(download(received * 1_000_000));
            }
            for phase in [
                RuntimeState::Verifying,
                RuntimeState::Extracting,
                RuntimeState::Ready,
            ] {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                progress.send_replace(phase);
            }
        }));
    }
}

#[cfg(any(test, feature = "storyboard"))]
impl Setup {
    pub(super) fn demo(failed: bool, cx: &mut App) -> Entity<Self> {
        let (progress, receiver) = watch::channel(RuntimeState::Idle);
        let mut demo = Demo {
            failed,
            progress,
            playback: None,
        };
        demo.replay(cx);
        cx.new(|cx| {
            let mut setup = Self::watch(receiver, cx);
            setup.demo = Some(demo);
            setup
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui::VisualContext as _;

    use super::*;

    #[gpui::test]
    fn dotnet_notices_follow_the_active_window_and_skip_cached_setup(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Host(Option<Notice>);

        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .children(self.0.as_ref().and_then(|notice| notice.layer(window, cx)))
            }
        }

        let (progress, receiver) = watch::channel(RuntimeState::Idle);
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
            let setup = cx.new(|cx| Setup::watch(receiver, cx));
            cx.set_global(Runtime(setup));
        });
        let open = |window: &mut Window, cx: &mut Context<Host>| {
            window.activate_window();
            Host(Notice::watch(window, cx, |host| &mut host.0))
        };
        let (_, first) = cx.add_window_view(open);
        first.simulate_accessibility_activation();
        let screen = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
        };
        progress.send_replace(RuntimeState::Checking);
        assert!(!screen(first).contains(".NET"));
        progress.send_replace(RuntimeState::Ready);
        first.executor().advance_clock(Duration::from_secs(1));
        assert!(!screen(first).contains(".NET"));

        progress.send_replace(RuntimeState::Downloading {
            received: 500_000,
            total: 1_000_000,
        });
        assert!(screen(first).contains("50%"));
        progress.send_replace(RuntimeState::Verifying);
        let visible = screen(first);
        assert!(visible.contains("Verifying .NET"));
        assert!(!visible.contains("Downloading"));
        progress.send_replace(RuntimeState::Failed("Offline".into()));
        assert!(screen(first).contains("Retry"));
        let mut first = gpui::VisualTestContext::from_window(first.window_handle(), first);
        let (_, second) = cx.add_window_view(open);
        second.simulate_accessibility_activation();
        assert!(screen(second).contains("Retry"));
        assert!(!screen(&mut first).contains("Retry"));

        second.simulate_keystrokes("f6 escape");
        first.update(|window, _| window.activate_window());
        assert!(!screen(&mut first).contains("Retry"));
        second.update(|window, _| window.activate_window());
        assert!(!screen(second).contains("Retry"));
        progress.send_replace(RuntimeState::Checking);
        progress.send_replace(RuntimeState::Failed("Offline".into()));
        assert!(screen(second).contains("Retry"));

        for key in ["f6", "tab", "enter"] {
            second.simulate_keystrokes(key);
            second.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
        }
        assert!(screen(second).contains("Checking .NET"));
        progress.send_replace(RuntimeState::Checking);
        progress.send_replace(RuntimeState::Failed("Offline".into()));
        let busy = screen(second);
        assert!(busy.contains("Checking .NET"), "{busy}");
        assert!(!busy.contains("Retry"));
        second.executor().advance_clock(Duration::from_secs(1));
        let failed = screen(second);
        assert!(failed.contains("Offline"));
        assert!(failed.contains("Retry"));
        progress.send_replace(RuntimeState::Ready);
        assert!(!screen(second).contains(".NET"));
    }
}
