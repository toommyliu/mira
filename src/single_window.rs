use futures::{FutureExt as _, future::Shared};
use gpui::{App, Entity, Global, Render, Task, Window, WindowHandle, WindowOptions};

enum Single<V: 'static> {
    Opening(Shared<Task<Option<WindowHandle<V>>>>),
    Open(WindowHandle<V>),
}

impl<V: 'static> Global for Single<V> {}

pub(crate) fn shown<V: 'static>(cx: &App) -> Option<WindowHandle<V>> {
    match cx.try_global::<Single<V>>()? {
        Single::Open(window) => Some(*window),
        Single::Opening(_) => None,
    }
}

pub(crate) fn when_open<V: 'static>(
    cx: &mut App,
    then: impl FnOnce(WindowHandle<V>, &mut App) + 'static,
) {
    match cx.try_global::<Single<V>>() {
        Some(Single::Open(window)) => then(*window, cx),
        Some(Single::Opening(opening)) => {
            let opening = opening.clone();
            cx.spawn(async move |cx| {
                if let Some(window) = opening.await {
                    cx.update(|cx| then(window, cx));
                }
            })
            .detach();
        }
        None => {}
    }
}

pub(crate) fn open<V: 'static + Render>(
    name: &'static str,
    options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    cx: &mut App,
) -> Task<Option<WindowHandle<V>>> {
    let opening = match cx.try_global::<Single<V>>() {
        Some(Single::Opening(opening)) => opening.clone(),
        _ => {
            let window = cx.open_window(options, build);
            let opening = cx
                .spawn(async move |cx| {
                    let window = window.await;
                    cx.update(|cx| match window {
                        Ok(window) => {
                            cx.set_global(Single::Open(window));
                            Some(window)
                        }
                        Err(error) => {
                            cx.remove_global::<Single<V>>();
                            tracing::error!(%error, "couldn't open {name}");
                            None
                        }
                    })
                })
                .shared();
            cx.set_global(Single::Opening(opening.clone()));
            opening
        }
    };
    cx.spawn(async move |_| opening.await)
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Context, IntoElement, TestAppContext, div};

    use super::*;

    struct Tool;

    impl Render for Tool {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    async fn requests_made_while_opening_share_the_window_that_opens(cx: &mut TestAppContext) {
        let [first, second] = cx.update(|cx| {
            [(); 2].map(|_| {
                open(
                    "the tool",
                    WindowOptions::default(),
                    |_, cx| cx.new(|_| Tool),
                    cx,
                )
            })
        });
        assert_eq!(cx.update(|cx| shown::<Tool>(cx)), None);
        let first = first.await.unwrap();
        assert_eq!(second.await, Some(first));
        assert_eq!(cx.windows(), [first.into()]);
        assert_eq!(cx.update(|cx| shown::<Tool>(cx)), Some(first));

        first
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        let reopened = cx.update(|cx| {
            open(
                "the tool",
                WindowOptions::default(),
                |_, cx| cx.new(|_| Tool),
                cx,
            )
        });
        let reopened = reopened.await.unwrap();
        assert_ne!(reopened, first);
        assert_eq!(cx.windows(), [reopened.into()]);
    }

    #[gpui::test]
    async fn a_window_closed_while_opening_closes_once_it_opens(cx: &mut TestAppContext) {
        let opening = cx.update(|cx| {
            let opening = open(
                "the tool",
                WindowOptions::default(),
                |_, cx| cx.new(|_| Tool),
                cx,
            );
            when_open::<Tool>(cx, |window, cx| {
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            });
            opening
        });
        assert!(opening.await.is_some());
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }
}
