use std::ops::Deref;

use gpui::{
    App, Context, Div, Entity, EntityId, ParentElement as _, SharedString, Styled as _,
    Subscription, Task, WeakEntity, Window, WindowHandle, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _,
    components::Empty,
    primitives::{
        Button, DropdownMenu,
        button::{Size, Variant},
    },
    v_flex,
};
use tokio::sync::watch;

use super::{
    Client, PlayerView,
    client::{TAB_MENU_WIDTH, ToggleTabMenu, bar_separator, bar_title, drag_area, window_bar},
    clock, redacted,
    shortcuts::keys_for,
    single_window::{self, Spec},
};
use crate::{accounts::account_settings::ClientMode, automation::settings::Automation};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolTarget {
    Selected,
    Pinned(EntityId),
}

pub(super) struct ShownTab {
    pub(super) id: EntityId,
    pub(super) view: WeakEntity<PlayerView>,
    pub(super) automation: Automation,
    pub(super) exit: crate::session::PlayerExit,
    title: SharedString,
    numbered: Option<SharedString>,
    switching: Option<ClientMode>,
    watching: Option<Vec<Task<()>>>,
    _renamed: Subscription,
}

impl ShownTab {
    pub(super) fn available(&self) -> bool {
        self.switching.is_none() && !self.exit.stopped()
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
            numbered: None,
            switching: None,
            watching: Some(Vec::new()),
            _renamed: Subscription::new(|| {}),
        }
    }
}

pub(super) struct Followed {
    client: Entity<Client>,
    several: bool,
    toggle_menu: bool,
    _changes: Subscription,
}

impl Followed {
    pub(super) fn new<T: TabTool>(client: Entity<Client>, cx: &mut Context<T>) -> Self {
        Self {
            _changes: cx.observe(&client, |tool, _, cx| tool.show(cx)),
            client,
            several: false,
            toggle_menu: false,
        }
    }

    #[cfg(test)]
    pub(super) fn fake(client: Entity<Client>) -> Self {
        Self {
            client,
            several: false,
            toggle_menu: false,
            _changes: Subscription::new(|| {}),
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
        cx.notify();
        self.show(cx);
    }

    fn toggle_tab_menu(&mut self, _: &ToggleTabMenu, window: &mut Window, cx: &mut Context<Self>) {
        if !mira_ui::nav::in_modal(window) {
            self.binding().client.toggle_menu = true;
            cx.notify();
        }
    }

    fn header(&mut self, title: &'static str, window: &Window, cx: &mut Context<Self>) -> Div {
        header(title, self.binding(), Self::retarget, window, cx)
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
    let (several, found) = {
        let client = client.read(cx);
        let titled = client.titled_views(cx);
        let ids: Vec<EntityId> = titled.iter().map(|(view, _)| view.entity_id()).collect();
        let selected = client.active_view(cx).map(|(view, _)| view.entity_id());
        let (resolved, id) = resolve(*target, &ids, selected);
        *target = resolved;
        let found = id.and_then(|id| {
            let index = ids.iter().position(|other| *other == id)?;
            let (view, title) = &titled[index];
            let numbered = titled
                .iter()
                .any(|(other, name)| other.entity_id() != id && name == title)
                .then(|| super::client::numbered_title(title, index));
            Some((view.clone(), title.clone(), numbered))
        });
        (ids.len() > 1, found)
    };
    if std::mem::replace(&mut client.several, several) != several {
        cx.notify();
    }
    let Some((view, title, numbered)) = found else {
        *shown = None;
        cx.notify();
        return true;
    };
    let player = view.read(cx);
    let switching = player.switch.as_ref().map(|switch| switch.to);
    let available = switching.is_none() && player.player_running();
    if let Some(current) = shown
        && current.id == view.entity_id()
        && current.exit.same(player.session.exit())
        && current.switching == switching
        && current.watching.is_some() == available
    {
        if current.title != title || current.numbered != numbered {
            current.title = title;
            current.numbered = numbered;
            cx.notify();
        }
        return false;
    }
    let automation = player.automation.clone();
    *shown = Some(ShownTab {
        id: view.entity_id(),
        view: view.downgrade(),
        title,
        numbered,
        exit: player.session.exit().clone(),
        switching,
        watching: available.then(|| watch(&automation, cx)),
        automation,
        _renamed: cx.observe(&view, |tool, _, cx| tool.show(cx)),
    });
    cx.notify();
    true
}

pub(super) fn unavailable(shown: Option<&ShownTab>, hint: &'static str) -> Div {
    let message = if let Some(to) = shown.and_then(|shown| shown.switching) {
        Empty::new(
            to.switching_label(),
            "The tab will log back in automatically.",
        )
    } else if shown.is_some() {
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
    TabBinding {
        client,
        target,
        shown,
    }: TabBinding<'_>,
    retarget: fn(&mut W, ToolTarget, &mut Context<W>),
    window: &Window,
    cx: &mut Context<W>,
) -> Div {
    let toggle_menu = std::mem::take(&mut client.toggle_menu);
    let target = *target;
    let follows = target == ToolTarget::Selected && client.several;
    let Some(shown) = shown else {
        return title_bar(tool, None, window, cx);
    };
    let title = shown.view.upgrade().map_or_else(
        || shown.title.clone(),
        |view| redacted::tab(view.read(cx), cx),
    );
    let title = match &shown.numbered {
        Some(numbered) if shown.title == title => numbered.clone(),
        _ => title,
    };
    let this = cx.weak_entity();
    let choose = move |target: ToolTarget, cx: &mut App| {
        this.update(cx, |this, cx| retarget(this, target, cx)).ok();
    };
    let source = client.downgrade();
    let menu = tab_menu(title, follows, window, cx)
        .items(move |_, cx| {
            source
                .upgrade()
                .map(|client| client.read(cx).tab_choices(target, choose.clone(), cx))
                .unwrap_or_default()
        })
        .refreshes_every(clock::TICK)
        .toggle(toggle_menu);
    title_bar(tool, Some(menu), window, cx)
}

pub(super) fn tab_menu(
    title: SharedString,
    follows: bool,
    window: &Window,
    cx: &App,
) -> DropdownMenu {
    let theme = cx.theme();
    let roomy = window.viewport_size().width >= theme.layout.split_forms;
    let label = if follows {
        format!("{title}, following the selected tab").into()
    } else {
        title.clone()
    };
    DropdownMenu::new("tab-menu")
        .trigger(
            Button::new("tab-menu-trigger", label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .shows_value()
                .tooltip("Choose tab")
                .when_some(keys_for(&ToggleTabMenu, cx), Button::shortcut)
                .flex_shrink(1.0)
                .min_w_0()
                .child(div().min_w_0().max_w(px(180.0)).truncate().child(title))
                .when(follows && roomy, |trigger| {
                    trigger.child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child("Following"),
                    )
                }),
        )
        .width(TAB_MENU_WIDTH)
}

pub(super) fn title_bar(
    tool: &'static str,
    menu: Option<DropdownMenu>,
    window: &Window,
    cx: &App,
) -> Div {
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
    use gpui::{AppContext as _, TestAppContext, VisualContext as _, VisualTestContext};

    use super::*;
    use crate::test_support::press;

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

    #[gpui::test]
    fn a_pinned_tool_follows_a_new_player_in_the_same_tab(cx: &mut TestAppContext) {
        use crate::windows::environment::{self, Environment};

        cx.update(mira_ui::init);
        let (view, game) = cx.add_window_view(PlayerView::detached);
        game.update(|window, cx| {
            let client = Client::empty_for_tests(&std::env::temp_dir(), cx);
            client.update(cx, |client, cx| client.hold(view.clone(), window, cx));
            environment::open(client, ToolTarget::Pinned(view.entity_id()), cx);
        });
        cx.run_until_parked();
        let tool = cx
            .update(|cx| single_window::shown::<Environment>(cx))
            .unwrap()
            .root(cx)
            .unwrap();
        let player = |cx: &mut TestAppContext| {
            tool.update(cx, |tool, _| {
                tool.binding().shown.as_ref().unwrap().player()
            })
        };
        assert_eq!(player(cx), Some(view.clone()));
        view.update(cx, |view, cx| {
            view.session = crate::ruffle::Runtime::detached().into();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(player(cx), Some(view));
    }

    #[gpui::test]
    fn picking_a_tab_stays_on_it_until_following_is_picked(cx: &mut TestAppContext) {
        use crate::{
            tabs::registry::TabWindow as _,
            windows::environment::{self, Environment},
        };

        cx.update(mira_ui::init);
        let (main, game) = cx.add_window_view(PlayerView::detached);
        let (client, alt) = game.update(|window, cx| {
            let client = Client::empty_for_tests(&std::env::temp_dir(), cx);
            let alt = cx.new(|cx| PlayerView::detached(window, cx));
            client.update(cx, |client, cx| {
                client.hold(main.clone(), window, cx);
                client.hold(alt.clone(), window, cx);
            });
            (client, alt)
        });
        let game = game.window_handle();
        cx.update(|cx| environment::open(client.clone(), ToolTarget::Selected, cx));
        cx.run_until_parked();
        let handle = cx
            .update(|cx| single_window::shown::<Environment>(cx))
            .unwrap();
        let environment = handle.root(cx).unwrap();
        let mut tool = VisualTestContext::from_window(handle.into(), cx);
        tool.simulate_accessibility_activation();
        tool.update(|window, cx| {
            window.activate_window();
            crate::windows::shortcuts::apply(cx);
        });
        let mut after = |keys: &[&'static str]| {
            for keys in keys {
                press(&mut tool, keys);
            }
            environment.update(&mut tool, |tool, _| {
                let tab = tool.binding();
                (*tab.target, tab.shown.as_ref().unwrap().id)
            })
        };
        let (main, alt) = (main.entity_id(), alt.entity_id());

        assert_eq!(
            after(&["tab", "enter", "down", "down", "enter"]),
            (ToolTarget::Pinned(alt), alt)
        );
        assert_eq!(after(&["cmd-k", "enter"]), (ToolTarget::Selected, main));
        assert_eq!(
            after(&["cmd-k", "down", "enter"]),
            (ToolTarget::Pinned(main), main),
            "a tab can be kept while the client has it selected"
        );
        assert_eq!(
            after(&["cmd-k", "cmd-k", "down", "down", "enter", "escape"]),
            (ToolTarget::Pinned(main), main),
            "the shortcut also closes the menu"
        );

        after(&["cmd-k", "enter"]);
        let announces = |text, tool: &mut VisualTestContext| {
            tool.run_until_parked();
            tool.update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
                .contains(text)
        };
        assert!(announces(
            "New tab (1), following the selected tab",
            &mut tool
        ));
        tool.simulate_keystrokes("cmd-k");
        assert!(announces("Now on New tab (1)", &mut tool));
        assert!(announces("New tab (2)", &mut tool));
        tool.simulate_keystrokes("escape");
        game.update(cx, |_, window, cx| {
            client.update(cx, |client, cx| client.close_tab(1, window, cx))
        })
        .unwrap();
        assert!(!announces("New tab (1)", &mut tool));
        assert!(
            !announces("following the selected tab", &mut tool),
            "one tab has nothing to follow"
        );

        tool.simulate_keystrokes("cmd-k");
        assert!(announces("MenuItemRadio", &mut tool));
        assert!(!announces("MenuItemCheckBox", &mut tool));
    }
}
