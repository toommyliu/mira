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

use crate::packages::dotnet::{self, RuntimeState};

const CHECK_DELAY: Duration = Duration::from_millis(150);
const FAILED: &str = "Couldn't set up .NET for C# scripts";

struct DotnetSetupGlobal(Entity<Setup>);

impl Global for DotnetSetupGlobal {}

pub(super) fn init(cx: &mut App) {
    if let Some(progress) = dotnet::progress() {
        let setup = cx.new(|cx| Setup::watch(progress, cx));
        cx.set_global(DotnetSetupGlobal(setup));
    }
}

#[derive(PartialEq)]
enum DotnetStatus {
    Hidden,
    Working(&'static str, Option<SharedString>),
    Failed {
        reason: SharedString,
        dismissed: Rc<Cell<bool>>,
    },
}

impl From<RuntimeState> for DotnetStatus {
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
    status: DotnetStatus,
    retry_until: Option<Instant>,
    _watch: Task<()>,
}

impl Setup {
    pub(super) fn current(cx: &App) -> Option<Entity<Self>> {
        Some(cx.try_global::<DotnetSetupGlobal>()?.0.clone())
    }

    fn watch(mut progress: watch::Receiver<RuntimeState>, cx: &mut Context<Self>) -> Self {
        let initial = progress.borrow_and_update().clone();
        let status = if initial == RuntimeState::Checking {
            progress.mark_changed();
            DotnetStatus::Hidden
        } else {
            DotnetStatus::from(initial)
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
                let status = DotnetStatus::from(state);
                let _ = this.update(cx, |setup, cx| {
                    if setup.status != status || matches!(status, DotnetStatus::Failed { .. }) {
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
        }
    }

    pub(super) fn failed(&self) -> bool {
        matches!(self.status, DotnetStatus::Failed { .. })
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.status, DotnetStatus::Failed { .. }) {
            return;
        }
        self.status = DotnetStatus::from(RuntimeState::Checking);
        self.retry_until = Some(cx.background_executor().now() + CHECK_DELAY);
        cx.notify();
        cx.background_spawn(async {
            dotnet::retry();
        })
        .detach();
    }

    fn toast(setup: &Entity<Self>, cx: &App) -> Option<Toast> {
        match &setup.read(cx).status {
            DotnetStatus::Hidden => None,
            DotnetStatus::Working(label, amount) => {
                let toast = Toast::new(*label).loading();
                Some(match amount {
                    Some(amount) => toast.body(amount.clone()),
                    None => toast,
                })
            }
            DotnetStatus::Failed { reason, dismissed } => {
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
                        .action("Try again", move |_, cx| setup.update(cx, Setup::retry)),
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
            DotnetStatus::Hidden => div(),
            DotnetStatus::Failed { reason, .. } => row.child(
                Alert::new("runtime-failed", Tone::Danger, FAILED)
                    .body(reason.clone())
                    .action(
                        Button::new("retry-dotnet", "Try again")
                            .size(Size::Small)
                            .tooltip("Set up .NET again without running a script")
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
            ),
            DotnetStatus::Working(label, amount) => row.child(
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

#[cfg(test)]
pub(super) fn test_runtime(initial: RuntimeState, cx: &mut App) -> watch::Sender<RuntimeState> {
    let (progress, receiver) = watch::channel(initial);
    let setup = cx.new(|cx| Setup::watch(receiver, cx));
    cx.set_global(DotnetSetupGlobal(setup));
    progress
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

        let progress = cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
            test_runtime(RuntimeState::Idle, cx)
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
        assert!(screen(first).contains("Try again"));
        let mut first = gpui::VisualTestContext::from_window(first.window_handle(), first);
        let (_, second) = cx.add_window_view(open);
        second.simulate_accessibility_activation();
        assert!(screen(second).contains("Try again"));
        assert!(!screen(&mut first).contains("Try again"));

        second.simulate_keystrokes("f6 escape");
        first.update(|window, _| window.activate_window());
        assert!(!screen(&mut first).contains("Try again"));
        second.update(|window, _| window.activate_window());
        assert!(!screen(second).contains("Try again"));
        progress.send_replace(RuntimeState::Checking);
        progress.send_replace(RuntimeState::Failed("Offline".into()));
        assert!(screen(second).contains("Try again"));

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
        assert!(!busy.contains("Try again"));
        second.executor().advance_clock(Duration::from_secs(1));
        let failed = screen(second);
        assert!(failed.contains("Offline"));
        assert!(failed.contains("Try again"));
        progress.send_replace(RuntimeState::Ready);
        assert!(!screen(second).contains(".NET"));
    }
}
