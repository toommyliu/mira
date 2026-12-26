use std::{ops::Deref, rc::Rc};

use gpui::{
    App, Context, Div, Entity, EntityId, ParentElement as _, SharedString, Styled as _,
    Subscription, Task, Transformation, WeakEntity, Window, WindowHandle, div,
    prelude::FluentBuilder as _, px, radians,
};
use mira_ui::{
    ActiveTheme as _,
    components::Empty,
    primitives::{
        Button, DropdownMenu, Icon, MenuItem,
        button::{Size, Variant},
        icon,
    },
    v_flex,
};
use tokio::sync::watch;

use super::{
    Client, PlayerView,
    client::{bar_separator, bar_title, drag_area, window_bar},
    single_window::{self, Spec},
};
use crate::automation::settings::Automation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolTarget {
    Selected,
    Pinned(EntityId),
}

pub(super) struct ShownTab {
    pub(super) id: EntityId,
    pub(super) view: WeakEntity<PlayerView>,
    pub(super) automation: Automation,
    pub(super) exit: crate::ruffle::PlayerExit,
    title: SharedString,
    watching: Option<Vec<Task<()>>>,
    _renamed: Subscription,
}

impl ShownTab {
    pub(super) fn available(&self) -> bool {
        !self.exit.stopped()
    }

    pub(super) fn player(&self) -> Option<Entity<PlayerView>> {
        self.view.upgrade().filter(|_| self.available())
    }

    pub(super) fn active_automation(&self) -> Option<&Automation> {
        self.available().then_some(&self.automation)
    }

    #[cfg(test)]
    pub(super) fn fake(title: &'static str, automation: Automation) -> Self {
        Self {
            id: EntityId::from(1),
            view: WeakEntity::new_invalid(),
            exit: Default::default(),
            automation,
            title: title.into(),
            watching: Some(Vec::new()),
            _renamed: Subscription::new(|| {}),
        }
    }
}

pub(super) struct Followed {
    client: Entity<Client>,
    _changes: Subscription,
}

impl Followed {
    pub(super) fn new<T: TabTool>(client: Entity<Client>, cx: &mut Context<T>) -> Self {
        Self {
            _changes: cx.observe(&client, |tool, _, cx| tool.show(cx)),
            client,
        }
    }
}

impl Deref for Followed {
    type Target = Entity<Client>;

    fn deref(&self) -> &Entity<Client> {
        &self.client
    }
}

pub(super) struct TabBinding<'a> {
    pub(super) client: &'a mut Followed,
    pub(super) target: &'a mut ToolTarget,
    pub(super) shown: &'a mut Option<ShownTab>,
}

pub(super) trait TabTool: gpui::Render {
    fn binding(&mut self) -> TabBinding<'_>;

    fn show(&mut self, cx: &mut Context<Self>);

    fn on_activation(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn retarget(&mut self, target: ToolTarget, cx: &mut Context<Self>) {
        *self.binding().target = target;
        self.show(cx);
    }

    fn header(&mut self, title: &'static str, window: &Window, cx: &mut Context<Self>) -> Div {
        let tab = self.binding();
        header(
            title,
            tab.client,
            tab.shown.as_ref(),
            *tab.target,
            Self::retarget,
            window,
            cx,
        )
    }
}

pub(super) fn open<T: TabTool>(
    spec: Spec<T>,
    client: Entity<Client>,
    target: ToolTarget,
    build: impl FnOnce(Entity<Client>, ToolTarget, &mut Window, &mut App) -> Entity<T> + 'static,
    cx: &mut App,
) {
    if let Some(shown) = single_window::shown::<T>(cx) {
        shown
            .update(cx, |tool, window, _| {
                if **tool.binding().client != client {
                    window.remove_window();
                }
            })
            .ok();
    }
    single_window::open(
        spec,
        move |tool, window, cx| {
            tool.retarget(target, cx);
            tool.on_activation(window, cx);
        },
        move |window, cx| build(client, target, window, cx),
        cx,
    )
    .detach();
}

pub(super) fn close<T: TabTool>(client: EntityId, cx: &mut App) {
    single_window::when_open(cx, move |handle: WindowHandle<T>, cx| {
        handle
            .update(cx, |tool, window, _| {
                if tool.binding().client.entity_id() == client {
                    window.remove_window();
                }
            })
            .ok();
    });
}

pub(super) fn follow<T: TabTool>(
    from: EntityId,
    to: Entity<Client>,
    moved: Vec<EntityId>,
    cx: &mut App,
) {
    single_window::when_open(cx, move |handle: WindowHandle<T>, cx| {
        handle
            .update(cx, |tool, _, cx| {
                let TabBinding { client, shown, .. } = tool.binding();
                let shows = |shown: &ShownTab| moved.contains(&shown.id);
                if client.entity_id() == from && shown.as_ref().is_some_and(shows) {
                    *client = Followed::new(to, cx);
                    tool.show(cx);
                }
            })
            .ok();
    });
}

fn resolve(
    target: ToolTarget,
    tabs: &[EntityId],
    selected: Option<EntityId>,
) -> (ToolTarget, Option<EntityId>) {
    match target {
        ToolTarget::Pinned(id) if tabs.contains(&id) => (target, Some(id)),
        _ => (ToolTarget::Selected, selected),
    }
}

pub(super) fn refresh<W: TabTool>(
    tool: &mut W,
    watch: impl FnOnce(&Automation, &mut Context<W>) -> Vec<Task<()>>,
    cx: &mut Context<W>,
) -> bool {
    let TabBinding {
        client,
        target,
        shown,
    } = tool.binding();
    let found = {
        let client = client.read(cx);
        let titled = client.titled_views(cx);
        let ids: Vec<EntityId> = titled.iter().map(|(view, _)| view.entity_id()).collect();
        let selected = client.active_view(cx).map(|(view, _)| view.entity_id());
        let (resolved, id) = resolve(*target, &ids, selected);
        *target = resolved;
        id.and_then(|id| titled.into_iter().find(|(view, _)| view.entity_id() == id))
    };
    let Some((view, title)) = found else {
        *shown = None;
        cx.notify();
        return true;
    };
    // Losing the player invalidates outstanding requests just like switching tabs.
    let available = view.read(cx).player_running();
    if let Some(current) = shown
        && current.id == view.entity_id()
        && current.watching.is_some() == available
    {
        if current.title != title {
            current.title = title;
            cx.notify();
        }
        return false;
    }
    let automation = view.read(cx).automation.clone();
    *shown = Some(ShownTab {
        id: view.entity_id(),
        view: view.downgrade(),
        title,
        exit: view.read(cx).session.exit.clone(),
        watching: available.then(|| watch(&automation, cx)),
        automation,
        _renamed: cx.observe(&view, |tool, _, cx| tool.show(cx)),
    });
    cx.notify();
    true
}

pub(super) fn unavailable(shown: Option<&ShownTab>, hint: &'static str) -> Div {
    let message = if shown.is_some() {
        Empty::new("Player stopped", "Close the tab and open a new one.")
    } else {
        Empty::new("No tabs open", hint)
    };
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .child(message)
}

pub(super) fn header<W: 'static>(
    tool: &'static str,
    client: &Entity<Client>,
    shown: Option<&ShownTab>,
    target: ToolTarget,
    retarget: fn(&mut W, ToolTarget, &mut Context<W>),
    window: &Window,
    cx: &mut Context<W>,
) -> Div {
    let (mut tabs, selected): (Vec<_>, _) = {
        let client = client.read(cx);
        (
            client
                .titled_views(cx)
                .into_iter()
                .map(|(view, title)| (view.entity_id(), title))
                .collect(),
            client.active_view(cx).map(|(view, _)| view.entity_id()),
        )
    };
    if tabs.len() > 1 {
        let mut counts = std::collections::HashMap::new();
        for (_, title) in &tabs {
            *counts.entry(title.clone()).or_insert(0) += 1;
        }
        for (index, (_, title)) in tabs.iter_mut().enumerate() {
            if counts[title] > 1 {
                *title = format!("{title} ({})", index + 1).into();
            }
        }
    }
    let this = cx.weak_entity();
    let menu = shown.map(|shown| {
        let title = tabs
            .iter()
            .find(|(id, _)| *id == shown.id)
            .map_or_else(|| shown.title.clone(), |(_, title)| title.clone());
        tab_menu(
            title,
            target,
            tabs,
            selected,
            move |target, _, cx| {
                let _ = this.update(cx, |this, cx| retarget(this, target, cx));
            },
            cx,
        )
    });
    title_bar(tool, menu, window, cx)
}

fn tab_menu(
    shown: SharedString,
    target: ToolTarget,
    tabs: Vec<(EntityId, SharedString)>,
    selected: Option<EntityId>,
    pick: impl Fn(ToolTarget, &mut Window, &mut App) + 'static,
    cx: &App,
) -> DropdownMenu {
    let pick = Rc::new(pick);
    let pinned = matches!(target, ToolTarget::Pinned(_));
    let theme = cx.theme();
    let label = if pinned {
        format!("{shown}, pinned").into()
    } else {
        shown.clone()
    };
    DropdownMenu::new("tab-menu")
        .trigger(
            Button::new("tab-menu-trigger", label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .shows_value()
                .flex_shrink(1.0)
                .min_w_0()
                .when(pinned, |trigger| {
                    trigger.start_slot(
                        icon(Icon::Pin, theme.foreground)
                            .size(Size::Small.icon_size())
                            .with_transformation(Transformation::rotate(radians(
                                std::f32::consts::FRAC_PI_4,
                            ))),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(180.0))
                        .truncate()
                        .text_color(theme.foreground)
                        .child(shown),
                ),
        )
        .items(move |_, _| {
            let choose = |choice: ToolTarget| {
                let pick = pick.clone();
                move |window: &mut Window, cx: &mut App| pick(choice, window, cx)
            };
            let mut items = vec![
                MenuItem::radio(
                    "Follow selected tab",
                    target == ToolTarget::Selected,
                    choose(ToolTarget::Selected),
                ),
                MenuItem::separator(),
                MenuItem::header("Pin to"),
            ];
            items.extend(tabs.iter().map(|(id, title)| {
                let item = MenuItem::radio(
                    title.clone(),
                    target == ToolTarget::Pinned(*id),
                    choose(ToolTarget::Pinned(*id)),
                )
                .id(("tab", *id));
                if selected == Some(*id) {
                    item.current("Selected tab")
                } else {
                    item
                }
            }));
            items
        })
}

fn title_bar(tool: &'static str, menu: Option<DropdownMenu>, window: &Window, cx: &App) -> Div {
    window_bar(window, cx)
        .child(bar_title(tool, cx))
        .when_some(menu, |bar, menu| bar.child(bar_separator(cx)).child(menu))
        .child(drag_area().flex_1())
}

pub(super) fn watch_changes<T: Send + Sync + 'static, W: 'static>(
    changes: watch::Receiver<T>,
    cx: &mut Context<W>,
) -> Task<()> {
    on_change(changes, cx, |_, cx| cx.notify())
}

pub(super) fn on_change<T: Send + Sync + 'static, W: 'static>(
    mut changes: watch::Receiver<T>,
    cx: &mut Context<W>,
    mut react: impl FnMut(&mut W, &mut Context<W>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while changes.changed().await.is_ok() {
            if this.update(cx, &mut react).is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, IntoElement, Render, size};

    use super::*;

    #[test]
    fn a_tool_follows_the_selected_tab_until_pinned_and_follows_again_when_its_tab_closes() {
        let [main, alt, gone] = [1, 2, 3].map(EntityId::from);
        let tabs = [main, alt];
        assert_eq!(
            resolve(ToolTarget::Selected, &tabs, Some(main)),
            (ToolTarget::Selected, Some(main))
        );
        assert_eq!(
            resolve(ToolTarget::Selected, &tabs, Some(alt)),
            (ToolTarget::Selected, Some(alt))
        );
        assert_eq!(
            resolve(ToolTarget::Pinned(alt), &tabs, Some(main)),
            (ToolTarget::Pinned(alt), Some(alt))
        );
        assert_eq!(
            resolve(ToolTarget::Pinned(gone), &tabs, Some(main)),
            (ToolTarget::Selected, Some(main))
        );
        assert_eq!(
            resolve(ToolTarget::Pinned(gone), &[], None),
            (ToolTarget::Selected, None)
        );
    }

    struct Scene(ToolTarget, &'static str);

    impl Render for Scene {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let [main, alt] = [1, 2].map(EntityId::from);
            let tabs = vec![(main, "Artix".into()), (alt, self.1.into())];
            let target = self.0;
            let (tool, shown) = match target {
                ToolTarget::Selected => ("Packets", "Artix"),
                ToolTarget::Pinned(_) => ("Environment", self.1),
            };
            let menu = tab_menu(shown.into(), target, tabs, Some(main), |_, _, _| {}, cx)
                .default_open(matches!(target, ToolTarget::Pinned(_)));
            div()
                .size_full()
                .bg(theme.background)
                .text_color(theme.foreground)
                .font_family(theme.font_family.clone())
                .child(title_bar(tool, Some(menu), window, cx))
        }
    }

    #[test]
    fn snapshot_tool_header() {
        for (name, target, alt, width) in [
            (
                "tool-header-following",
                ToolTarget::Selected,
                "Alt 1",
                420.0,
            ),
            (
                "tool-header-pinned",
                ToolTarget::Pinned(EntityId::from(2)),
                "Alt 1",
                420.0,
            ),
            (
                "tool-header-narrow",
                ToolTarget::Pinned(EntityId::from(2)),
                "Sepulchure farm alt",
                340.0,
            ),
        ] {
            for path in mira_ui::snapshot(name, size(px(width), px(260.0)), move |_, cx| {
                cx.new(|_| Scene(target, alt))
            }) {
                assert!(path.exists(), "{} was not written", path.display());
            }
        }
    }
}
