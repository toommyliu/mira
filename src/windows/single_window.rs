use futures::{FutureExt as _, future::Shared};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Global, Pixels, Render, Size, Task, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, point, px,
};

pub(crate) struct Spec<V> {
    pub(crate) name: &'static str,
    pub(crate) title: &'static str,
    pub(crate) size: Size<Pixels>,
    pub(crate) min_size: Size<Pixels>,
    pub(crate) root: fn(&V) -> &FocusHandle,
}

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

pub(super) fn keep_focus<V: 'static>(root: FocusHandle, window: &mut Window, cx: &mut Context<V>) {
    cx.on_focus_lost(window, move |_, window, cx| {
        let survivor = window.focus_lost_restore_target(cx);
        window.focus(survivor.as_ref().unwrap_or(&root), cx);
    })
    .detach();
}

pub(crate) fn open<V: 'static + Render>(
    spec: Spec<V>,
    reuse: impl FnOnce(&mut V, &mut Window, &mut Context<V>),
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    cx: &mut App,
) -> Task<Option<WindowHandle<V>>> {
    if let Some(shown) = shown::<V>(cx)
        && shown
            .update(cx, |view, window, cx| {
                window.activate_window();
                reuse(view, window, cx);
            })
            .is_ok()
    {
        return Task::ready(Some(shown));
    }
    let opening = match cx.try_global::<Single<V>>() {
        Some(Single::Opening(opening)) => opening.clone(),
        _ => {
            let Spec {
                name,
                title,
                size,
                min_size,
                root,
            } = spec;
            let options = WindowOptions {
                // AccessKit starts unfocused. Let GPUI install the adapter before
                // macOS delivers the first key-window notification.
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
                window_min_size: Some(min_size),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(12.0), px(12.0))),
                }),
                app_owns_titlebar_drag: true,
                ..Default::default()
            };
            let window = cx.open_window(options, move |window, cx| {
                super::native::anchor_content_during_resize(window, cx);
                let view = build(window, cx);
                let root = root(view.read(cx)).clone();
                if window.focused(cx).is_none() {
                    window.focus(&root, cx);
                }
                view.update(cx, |_, cx| keep_focus(root, window, cx));
                window.activate_window();
                view
            });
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
    use gpui::{
        AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _, TestAppContext,
        div, size,
    };

    use super::*;

    struct Tool {
        root: FocusHandle,
        field: FocusHandle,
        reused: usize,
    }

    impl Render for Tool {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .track_focus(&self.root)
                .child(div().track_focus(&self.field))
        }
    }

    fn open_tool(focus_field: bool, cx: &mut App) -> Task<Option<WindowHandle<Tool>>> {
        open(
            Spec {
                name: "the tool",
                title: "Tool",
                size: size(px(400.0), px(300.0)),
                min_size: size(px(200.0), px(150.0)),
                root: |tool: &Tool| &tool.root,
            },
            |tool, _, _| tool.reused += 1,
            move |window, cx| {
                let tool = cx.new(|cx| Tool {
                    root: cx.focus_handle(),
                    field: cx.focus_handle(),
                    reused: 0,
                });
                if focus_field {
                    window.focus(&tool.read(cx).field.clone(), cx);
                }
                tool
            },
            cx,
        )
    }

    fn focused(tool: WindowHandle<Tool>, cx: &mut TestAppContext) -> Option<FocusHandle> {
        tool.update(cx, |_, window, cx| window.focused(cx)).unwrap()
    }

    #[gpui::test]
    async fn requests_made_while_opening_share_the_window_that_opens(cx: &mut TestAppContext) {
        let [first, second] = cx.update(|cx| [(); 2].map(|_| open_tool(false, cx)));
        assert_eq!(cx.update(|cx| shown::<Tool>(cx)), None);
        let first = first.await.unwrap();
        assert_eq!(second.await, Some(first));
        assert_eq!(cx.windows(), [first.into()]);
        assert_eq!(cx.update(|cx| shown::<Tool>(cx)), Some(first));

        first
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        let reopened = cx.update(|cx| open_tool(false, cx)).await.unwrap();
        assert_ne!(reopened, first);
        assert_eq!(cx.windows(), [reopened.into()]);
    }

    #[gpui::test]
    async fn a_window_closed_while_opening_closes_once_it_opens(cx: &mut TestAppContext) {
        let opening = cx.update(|cx| {
            let opening = open_tool(false, cx);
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

    #[gpui::test]
    async fn opening_a_shown_window_brings_it_forward_and_updates_it(cx: &mut TestAppContext) {
        let tool = cx.update(|cx| open_tool(false, cx)).await.unwrap();
        let other = cx.add_window(|_, cx| Tool {
            root: cx.focus_handle(),
            field: cx.focus_handle(),
            reused: 0,
        });
        other
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();

        let reopened = cx.update(|cx| open_tool(false, cx)).await;
        assert_eq!(reopened, Some(tool));
        assert_eq!(cx.windows(), [tool.into(), other.into()]);
        assert_eq!(cx.update(|cx| cx.active_window()), Some(tool.into()));
        assert_eq!(tool.update(cx, |tool, _, _| tool.reused).unwrap(), 1);
    }

    #[gpui::test]
    async fn a_new_window_focuses_its_root_unless_the_view_chose_a_field(cx: &mut TestAppContext) {
        let tool = cx.update(|cx| open_tool(false, cx)).await.unwrap();
        let root = tool.update(cx, |tool, _, _| tool.root.clone()).unwrap();
        assert_eq!(focused(tool, cx), Some(root));
        tool.update(cx, |_, window, _| window.remove_window())
            .unwrap();

        let tool = cx.update(|cx| open_tool(true, cx)).await.unwrap();
        let field = tool.update(cx, |tool, _, _| tool.field.clone()).unwrap();
        assert_eq!(focused(tool, cx), Some(field));
    }

    #[gpui::test]
    async fn focus_returns_to_the_root_when_the_focused_element_goes_away(cx: &mut TestAppContext) {
        let tool = cx.update(|cx| open_tool(true, cx)).await.unwrap();
        cx.run_until_parked();
        let (root, gone) = cx.update(|cx| {
            (
                tool.update(cx, |tool, _, _| tool.root.clone()).unwrap(),
                cx.focus_handle(),
            )
        });
        tool.update(cx, |_, window, cx| window.focus(&gone, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(focused(tool, cx), Some(root));
    }
}
