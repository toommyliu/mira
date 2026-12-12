use std::rc::Rc;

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
    Client, RuffleView,
    client::{bar_separator, bar_title, drag_area, window_bar},
};
use crate::{
    automation::settings::Automation,
    single_window::{self, Spec},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Selected,
    Pinned(EntityId),
}

pub(super) struct ShownTab {
    pub(super) id: EntityId,
    pub(super) view: WeakEntity<RuffleView>,
    pub(super) automation: Automation,
    failure: crate::ruffle::PlayerFailure,
    title: SharedString,
    watching: Option<Vec<Task<()>>>,
    _renamed: Subscription,
}

impl ShownTab {
    pub(super) fn available(&self) -> bool {
        self.failure.get().is_none()
    }

    pub(super) fn player(&self) -> Option<Entity<RuffleView>> {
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
            failure: Default::default(),
            automation,
            title: title.into(),
            watching: Some(Vec::new()),
            _renamed: Subscription::new(|| {}),
        }
    }
}

pub(super) fn open<T: gpui::Render>(
    spec: Spec<T>,
    client: Entity<Client>,
    owner: fn(&T) -> &Entity<Client>,
    reuse: impl FnOnce(&mut T, &mut Window, &mut Context<T>),
    build: impl FnOnce(Entity<Client>, &mut Window, &mut App) -> Entity<T> + 'static,
    cx: &mut App,
) {
    if let Some(shown) = single_window::shown::<T>(cx) {
        shown
            .update(cx, |tool, window, _| {
                if *owner(tool) != client {
                    window.remove_window();
                }
            })
            .ok();
    }
    single_window::open(spec, reuse, move |window, cx| build(client, window, cx), cx).detach();
}

pub(super) fn close<T: gpui::Render>(
    client: EntityId,
    owner: fn(&T) -> &Entity<Client>,
    cx: &mut App,
) {
    single_window::when_open(cx, move |handle: WindowHandle<T>, cx| {
        handle
            .update(cx, |tool, window, _| {
                if owner(tool).entity_id() == client {
                    window.remove_window();
                }
            })
            .ok();
    });
}

fn resolve(
    target: Target,
    tabs: &[EntityId],
    selected: Option<EntityId>,
) -> (Target, Option<EntityId>) {
    match target {
        Target::Pinned(id) if tabs.contains(&id) => (target, Some(id)),
        _ => (Target::Selected, selected),
    }
}

pub(super) fn show<W: 'static>(
    shown: &mut Option<ShownTab>,
    target: &mut Target,
    client: &Entity<Client>,
    reshow: fn(&mut W, &mut Context<W>),
    watch: impl FnOnce(&Automation, &mut Context<W>) -> Vec<Task<()>>,
    cx: &mut Context<W>,
) -> bool {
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
        failure: view.read(cx).session.failure.clone(),
        watching: available.then(|| watch(&automation, cx)),
        automation,
        _renamed: cx.observe(&view, move |this, _, cx| reshow(this, cx)),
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
    target: Target,
    retarget: fn(&mut W, Target, &mut Context<W>),
    window: &Window,
    cx: &mut Context<W>,
) -> Div {
    let (tabs, selected) = {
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
    let this = cx.weak_entity();
    let menu = shown.map(|shown| {
        tab_menu(
            shown.title.clone(),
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
    target: Target,
    tabs: Vec<(EntityId, SharedString)>,
    selected: Option<EntityId>,
    pick: impl Fn(Target, &mut Window, &mut App) + 'static,
    cx: &App,
) -> DropdownMenu {
    let pick = Rc::new(pick);
    let pinned = matches!(target, Target::Pinned(_));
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
            let choose = |choice: Target| {
                let pick = pick.clone();
                move |window: &mut Window, cx: &mut App| pick(choice, window, cx)
            };
            let mut items = vec![
                MenuItem::radio(
                    "Follow selected tab",
                    target == Target::Selected,
                    choose(Target::Selected),
                ),
                MenuItem::separator(),
                MenuItem::header("Pin to"),
            ];
            items.extend(tabs.iter().map(|(id, title)| {
                let item = MenuItem::radio(
                    title.clone(),
                    target == Target::Pinned(*id),
                    choose(Target::Pinned(*id)),
                );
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
    mut changes: watch::Receiver<T>,
    cx: &mut Context<W>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while changes.changed().await.is_ok() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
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
            resolve(Target::Selected, &tabs, Some(main)),
            (Target::Selected, Some(main))
        );
        assert_eq!(
            resolve(Target::Selected, &tabs, Some(alt)),
            (Target::Selected, Some(alt))
        );
        assert_eq!(
            resolve(Target::Pinned(alt), &tabs, Some(main)),
            (Target::Pinned(alt), Some(alt))
        );
        assert_eq!(
            resolve(Target::Pinned(gone), &tabs, Some(main)),
            (Target::Selected, Some(main))
        );
        assert_eq!(
            resolve(Target::Pinned(gone), &[], None),
            (Target::Selected, None)
        );
    }

    struct Scene(Target, &'static str);

    impl Render for Scene {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let [main, alt] = [1, 2].map(EntityId::from);
            let tabs = vec![(main, "Artix".into()), (alt, self.1.into())];
            let target = self.0;
            let (tool, shown) = match target {
                Target::Selected => ("Packets", "Artix"),
                Target::Pinned(_) => ("Environment", self.1),
            };
            let menu = tab_menu(shown.into(), target, tabs, Some(main), |_, _, _| {}, cx)
                .default_open(matches!(target, Target::Pinned(_)));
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
            ("tool-header-following", Target::Selected, "Alt 1", 420.0),
            (
                "tool-header-pinned",
                Target::Pinned(EntityId::from(2)),
                "Alt 1",
                420.0,
            ),
            (
                "tool-header-narrow",
                Target::Pinned(EntityId::from(2)),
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
