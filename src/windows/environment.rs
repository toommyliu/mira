use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone,
    components::{Chips, Disclosure},
    h_flex,
    primitives::{
        Align, Button, Checkbox, CheckedState, Dialog, DropdownMenu, Icon, Input, InputEvent,
        MenuItem, Scrollbar, Switch,
        button::{Size, Variant},
    },
    theme::{RING_ROOM, tabular},
    v_flex,
};

use super::{
    Client,
    client::CloseSession,
    form::{choices_row, note, row, section},
    manager::plural,
    shown_tab::{self, Followed, ShownTab, TabBinding, TabTool, ToolTarget, watch_changes},
    single_window::Spec,
};
use crate::{
    automation::{
        boosts::{Fetched, Owned},
        drops::{self, Waiting},
        quests::{self, Registered},
        register_items,
        settings::Automation,
    },
    bridge::BridgeError,
    domain::{inventory::ItemQuery, player::Boost, positive_id},
    ruffle::Command,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 420.0;
const MIN_WIDTH: f32 = 340.0;
const MIN_HEIGHT: f32 = 280.0;

const MAX_LIST: usize = 1024;

type Answer<T> = super::PlayerReply<Result<T, BridgeError>>;

pub(super) fn open(client: Entity<Client>, target: ToolTarget, cx: &mut App) {
    shown_tab::open(
        Spec {
            name: "the environment",
            title: "Environment",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            root: |environment: &Environment| &environment.focus,
        },
        client,
        target,
        |client, target, window, cx| cx.new(|cx| Environment::new(client, target, window, cx)),
        cx,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Drops,
    Quests,
    Boosts,
}

impl List {
    const ALL: [List; 3] = [List::Drops, List::Quests, List::Boosts];

    fn label(self) -> &'static str {
        match self {
            List::Drops => "Pick up",
            List::Quests => "Turn in",
            List::Boosts => "Use",
        }
    }

    fn input_label(self) -> &'static str {
        match self {
            List::Drops => "Add drops to pick up",
            List::Quests => "Add quests to turn in",
            List::Boosts => "Add boosts to use",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            List::Drops => "Tainted Gem, 18927",
            List::Quests => "2857, 6552:45230",
            List::Boosts => "Gold Boost! (60 min)",
        }
    }

    fn clear_title(self, automation: &Automation) -> String {
        let (count, one, many) = match self {
            List::Drops => (automation.drops().items.len(), "drop", "drops"),
            List::Quests => (automation.quests().quests.len(), "quest", "quests"),
            List::Boosts => (automation.boosts().items.len(), "boost", "boosts"),
        };
        format!("Clear {count} {}?", if count == 1 { one } else { many })
    }

    fn note(self) -> &'static str {
        match self {
            List::Drops => "Click a bell to beep when that item drops.",
            List::Quests => "Specify an item ID after a colon to choose a reward.",
            List::Boosts => "First listed of each kind wins.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    CopyToAll,
    Clear(List),
    ClearAll,
}

struct Unreadable {
    text: String,
    reason: SharedString,
}

enum Fetch {
    Idle,
    Finding {
        _reply: Task<()>,
    },
    Picking {
        found: Vec<Owned>,
        bank_loaded: bool,
        picked: Vec<bool>,
    },
    Adding {
        _reply: Task<()>,
    },
    Said(SharedString, Tone),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    Rewards,
    Requirements,
}

impl Taken {
    const ALL: [Taken; 2] = [Taken::Rewards, Taken::Requirements];

    fn label(self) -> &'static str {
        match self {
            Taken::Rewards => "Rewards",
            Taken::Requirements => "Requirements",
        }
    }

    fn flag(self, config: &mut quests::QuestConfig) -> &mut bool {
        match self {
            Taken::Rewards => &mut config.accept_rewards,
            Taken::Requirements => &mut config.accept_requirements,
        }
    }
}

enum QuestChange {
    Take(Taken),
    Add(Vec<Registered>),
    Edit(i32, Registered),
}

impl QuestChange {
    fn apply(&self, state: &mut quests::QuestRegistryState) {
        match self {
            QuestChange::Take(taken) => *taken.flag(&mut state.config) = true,
            QuestChange::Add(quests) => state.register(quests.iter().copied()),
            QuestChange::Edit(id, quest) => {
                if !state.quests.iter().any(|entry| entry.quest_id == *id) {
                    return;
                }
                if *id != quest.quest_id {
                    state.unregister(&[quest.quest_id]);
                }
                if let Some(entry) = state.quests.iter_mut().find(|entry| entry.quest_id == *id) {
                    *entry = *quest;
                }
            }
        }
    }
}

enum Pickup {
    Idle,
    Checking {
        _reply: Task<()>,
        change: QuestChange,
    },
    Asking {
        change: QuestChange,
        waiting: Vec<Waiting>,
        picked: Vec<bool>,
    },
}

pub(super) struct Environment {
    client: Followed,
    focus: FocusHandle,
    target: ToolTarget,
    shown: Option<ShownTab>,
    inputs: [Entity<Input>; 3],
    unreadable: Option<Unreadable>,
    fetch: Fetch,
    pickup: Pickup,
    confirm: Option<Confirm>,
    unlisted: bool,
    scroll: ScrollHandle,
    columns: [ScrollHandle; 2],
    _subscriptions: Vec<Subscription>,
}

impl TabTool for Environment {
    fn binding(&mut self) -> TabBinding<'_> {
        TabBinding {
            client: &mut self.client,
            target: &mut self.target,
            shown: &mut self.shown,
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::refresh(
            self,
            |automation, cx| {
                vec![
                    watch_changes(automation.watch_drops(), cx),
                    watch_changes(automation.watch_quests(), cx),
                    watch_changes(automation.watch_boosts(), cx),
                    watch_changes(automation.watch_quest_items(), cx),
                ]
            },
            cx,
        );
        match switched {
            shown_tab::Change::Unchanged => {}
            shown_tab::Change::Player => self.cancel_requests(),
            shown_tab::Change::Tab => self.reset(cx),
        }
    }
}

impl Environment {
    fn new(
        client: Entity<Client>,
        target: ToolTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let inputs = List::ALL.map(|list| {
            cx.new(|cx| {
                Input::new(list.input_label(), cx)
                    .placeholder(list.placeholder())
                    .max_length(MAX_LIST)
            })
        });
        let mut subscriptions = Vec::new();
        for (list, input) in List::ALL.into_iter().zip(&inputs) {
            subscriptions.push(
                cx.subscribe(input, move |this, input, event, cx| match event {
                    InputEvent::Submitted => this.add(list, cx),
                    InputEvent::Changed => {
                        let text = input.read(cx).text();
                        if list == List::Quests
                            && this
                                .unreadable
                                .as_ref()
                                .is_some_and(|unreadable| unreadable.text != text)
                        {
                            this.unreadable = None;
                            cx.notify();
                        }
                    }
                }),
            );
            subscriptions.push(
                cx.on_blur(&input.focus_handle(cx), window, move |this, _, cx| {
                    this.add(list, cx)
                }),
            );
        }
        let mut environment = Self {
            client: Followed::new(client, cx),
            focus: cx.focus_handle(),
            target,
            shown: None,
            inputs,
            unreadable: None,
            fetch: Fetch::Idle,
            pickup: Pickup::Idle,
            confirm: None,
            unlisted: false,
            scroll: ScrollHandle::new(),
            columns: [ScrollHandle::new(), ScrollHandle::new()],
            _subscriptions: subscriptions,
        };
        environment.show(cx);
        environment
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        for input in &self.inputs {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.cancel_requests();
        self.unlisted = self
            .automation()
            .is_some_and(|automation| automation.drops().config.acts_on_unregistered());
    }

    fn cancel_requests(&mut self) {
        self.unreadable = None;
        self.fetch = Fetch::Idle;
        self.pickup = Pickup::Idle;
        self.confirm = None;
    }

    fn automation(&self) -> Option<&Automation> {
        self.shown.as_ref().and_then(ShownTab::active_automation)
    }

    fn input(&self, list: List) -> &Entity<Input> {
        &self.inputs[list as usize]
    }

    fn add(&mut self, list: List, cx: &mut Context<Self>) {
        let Some(automation) = self.automation().cloned() else {
            return;
        };
        let input = self.input(list).clone();
        let text = input.read(cx).text().to_owned();
        if text.trim().is_empty() {
            return;
        }
        let mut left = String::new();
        match list {
            List::Drops => {
                automation.update_drops(|state| register_items(&mut state.items, items(&text)));
            }
            List::Boosts => {
                automation.update_boosts(|state| register_items(&mut state.items, items(&text)));
            }
            List::Quests => {
                if !matches!(self.pickup, Pickup::Idle) {
                    return;
                }
                let (quests, unreadable) = read_quests(&text);
                if let Some(unreadable) = &unreadable {
                    left.clone_from(&unreadable.text);
                }
                self.unreadable = unreadable;
                if !quests.is_empty() {
                    self.change_quests(QuestChange::Add(quests), cx);
                }
            }
        }
        input.update(cx, |input, cx| input.set_text(left, cx));
        cx.notify();
    }

    fn ask<T>(
        &self,
        command: impl FnOnce(async_channel::Sender<Result<T, BridgeError>>) -> Command,
        cx: &mut App,
    ) -> Option<Answer<T>> {
        let view = self.shown.as_ref()?.player()?;
        Some(view.read(cx).request(command))
    }

    fn fetch_boosts(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = self.ask(Command::FetchBoosts, cx) else {
            return;
        };
        let reply = cx.spawn(async move |this, cx| {
            let found = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.fetch = match found {
                    Ok(Ok(found)) => this.offer(found),
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "couldn't fetch boosts");
                        Fetch::Said("Couldn't fetch boosts".into(), Tone::Danger)
                    }
                    Err(_) => Fetch::Said("The tab closed".into(), Tone::Danger),
                };
                cx.notify();
            });
        });
        self.fetch = Fetch::Finding { _reply: reply };
        cx.notify();
    }

    fn offer(&self, result: Fetched) -> Fetch {
        let (found, bank_loaded) = match result {
            Fetched::NotReady => return Fetch::Said("Game not ready".into(), Tone::Warning),
            Fetched::InventoryOnly(found) => (found, false),
            Fetched::All(found) => (found, true),
        };
        let listed = self
            .automation()
            .map(|automation| automation.boosts().items)
            .unwrap_or_default();
        if found.iter().all(|owned| is_listed(&listed, owned)) {
            if !bank_loaded {
                Fetch::Said("Bank didn't load".into(), Tone::Warning)
            } else if found.is_empty() {
                Fetch::Said("No boosts found".into(), Tone::Neutral)
            } else {
                Fetch::Said("Every boost you own is listed".into(), Tone::Neutral)
            }
        } else {
            let picked = vec![false; found.len()];
            Fetch::Picking {
                found,
                bank_loaded,
                picked,
            }
        }
    }

    fn add_picked(&mut self, cx: &mut Context<Self>) {
        let Fetch::Picking { found, picked, .. } = std::mem::replace(&mut self.fetch, Fetch::Idle)
        else {
            return;
        };
        let picked: Vec<Owned> = found
            .into_iter()
            .zip(picked)
            .filter_map(|(owned, picked)| picked.then_some(owned))
            .collect();
        let Some(answer) = self.ask(|missed| Command::TakeBoosts { picked, missed }, cx) else {
            return cx.notify();
        };
        let reply = cx.spawn(async move |this, cx| {
            let missed = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.fetch = match missed {
                    Ok(Ok(missed)) => match missed.len() {
                        0 => Fetch::Idle,
                        count => Fetch::Said(
                            format!("Couldn't withdraw {}", plural(count, "boost")).into(),
                            Tone::Warning,
                        ),
                    },
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "couldn't add boosts");
                        Fetch::Said("Couldn't add boosts".into(), Tone::Danger)
                    }
                    Err(_) => Fetch::Said("The tab closed".into(), Tone::Danger),
                };
                cx.notify();
            });
        });
        self.fetch = Fetch::Adding { _reply: reply };
        cx.notify();
    }

    fn change_quests(&mut self, change: QuestChange, cx: &mut Context<Self>) {
        let Some(automation) = self.automation().cloned() else {
            return;
        };
        let mut after = automation.quests();
        change.apply(&mut after);
        let sweeps = automation.drops().config.enabled
            && (after.config.accept_rewards || after.config.accept_requirements);
        let answer = sweeps
            .then(|| self.ask(|waiting| Command::QuestPickups { after, waiting }, cx))
            .flatten();
        let Some(answer) = answer else {
            automation.update_quests(|state| change.apply(state));
            return cx.notify();
        };
        let reply = cx.spawn(async move |this, cx| {
            let waiting = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                let Pickup::Checking { change, .. } =
                    std::mem::replace(&mut this.pickup, Pickup::Idle)
                else {
                    return;
                };
                match waiting {
                    Ok(Ok(waiting)) if !waiting.is_empty() => {
                        let picked = vec![true; waiting.len()];
                        this.pickup = Pickup::Asking {
                            change,
                            waiting,
                            picked,
                        };
                    }
                    Ok(found) => {
                        if let Err(error) = found {
                            tracing::warn!(%error, "couldn't check the drop list");
                        }
                        if let Some(automation) = this.automation() {
                            automation.update_quests(|state| change.apply(state));
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        });
        self.pickup = Pickup::Checking {
            _reply: reply,
            change,
        };
        cx.notify();
    }

    fn confirm_pickup(&mut self, cx: &mut Context<Self>) {
        let Pickup::Asking {
            change,
            waiting,
            picked,
        } = std::mem::replace(&mut self.pickup, Pickup::Idle)
        else {
            return;
        };
        let Some(automation) = self.automation() else {
            return;
        };
        let held: Vec<i32> = waiting
            .iter()
            .zip(picked)
            .filter_map(|(waiting, picked)| (!picked).then_some(waiting.item_id))
            .collect();
        if !held.is_empty() {
            automation.update_drops(|state| {
                for id in held {
                    if !state.held.contains(&id) {
                        state.held.push(id);
                    }
                }
            });
        }
        automation.update_quests(|state| change.apply(state));
        cx.notify();
    }

    fn pick_waiting(&mut self, index: usize, on: bool, cx: &mut Context<Self>) {
        if let Pickup::Asking { picked, .. } = &mut self.pickup
            && let Some(picked) = picked.get_mut(index)
        {
            *picked = on;
            cx.notify();
        }
    }

    fn pick(&mut self, index: usize, on: bool, cx: &mut Context<Self>) {
        if let Fetch::Picking { picked, .. } = &mut self.fetch
            && let Some(picked) = picked.get_mut(index)
        {
            *picked = on;
            cx.notify();
        }
    }

    fn copy_targets(&self, cx: &App) -> Vec<Entity<super::PlayerView>> {
        let Some(shown) = self.shown.as_ref().filter(|shown| shown.available()) else {
            return Vec::new();
        };
        let mut targets = self.client.read(cx).views();
        targets.retain(|view| view.entity_id() != shown.id && view.read(cx).player_running());
        targets
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        let (Some(confirm), Some(shown)) = (
            self.confirm.take(),
            self.shown.as_ref().filter(|tab| tab.available()),
        ) else {
            return;
        };
        match confirm {
            Confirm::Clear(list) => clear(&shown.automation, list),
            Confirm::ClearAll => {
                for list in List::ALL {
                    clear(&shown.automation, list);
                }
            }
            Confirm::CopyToAll => {
                for view in self.copy_targets(cx) {
                    view.read(cx)
                        .automation
                        .copy_environment_from(&shown.automation);
                }
            }
        }
        cx.notify();
    }

    fn list_field(
        &self,
        list: List,
        enabled: bool,
        note: Div,
        chips: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = cx.theme().layout;
        let input = self.input(list).clone();
        input.update(cx, |input, cx| input.set_disabled(!enabled, cx));
        let typed = div()
            .child(input.clone())
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    input.update(cx, |input, cx| input.set_text("", cx));
                }
            });
        v_flex()
            .gap(layout.space(1.5))
            .when(chips, |field| field.mb(layout.space(0.5)))
            .child(row(layout, list.label(), enabled, typed))
            .child(note)
            .into_any_element()
    }

    fn clear_button(&self, list: List, cx: &mut Context<Self>) -> Button {
        Button::new(("clear-list", list as usize), "Clear")
            .size(Size::Small)
            .variant(Variant::Ghost)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm = Some(Confirm::Clear(list));
                cx.notify();
            }))
    }

    fn bulk_actions(
        &self,
        can_copy: bool,
        can_clear: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let layout = cx.theme().layout;
        let actions = [
            (
                "copy-to-all",
                "Copy to all tabs…",
                Confirm::CopyToAll,
                can_copy,
            ),
            ("clear-all", "Clear all…", Confirm::ClearAll, can_clear),
        ];
        let view = cx.weak_entity();
        let request = move |action| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |env, cx| {
                    env.confirm = Some(action);
                    cx.notify();
                });
            }
        };
        let row = h_flex()
            .debug_selector(|| "environment-actions".into())
            .flex_none()
            .gap(layout.space(1.0));
        if window.viewport_size().width < layout.split_forms {
            return row.child(
                DropdownMenu::new("environment-bulk-menu")
                    .align(Align::End)
                    .trigger(
                        Button::icon("bulk-actions", Icon::Ellipsis, "Environment actions")
                            .size(Size::Small)
                            .disabled(!can_copy && !can_clear),
                    )
                    .items(move |_, _| {
                        actions
                            .map(|(_, label, action, enabled)| {
                                MenuItem::action(label, request(action)).disabled(!enabled)
                            })
                            .into()
                    }),
            );
        }
        row.children(actions.map(|(id, label, action, enabled)| {
            let request = request(action);
            Button::new(id, label)
                .size(Size::Small)
                .disabled(!enabled)
                .when(action == Confirm::CopyToAll, |button| {
                    button.tooltip("Give every other tab this tab's lists and rules")
                })
                .when(action == Confirm::ClearAll, |button| {
                    button.variant(Variant::Ghost)
                })
                .on_click(move |_, window, cx| request(window, cx))
        }))
    }

    fn edit_quest(&mut self, id: i32, text: String, cx: &mut Context<Self>) {
        let quest = if matches!(self.pickup, Pickup::Idle) {
            read_quest(text.trim())
        } else {
            Err("Couldn’t edit the quest while checking drops. Try again.".into())
        };
        match quest {
            Ok(quest) => {
                self.unreadable = None;
                self.change_quests(QuestChange::Edit(id, quest), cx);
            }
            Err(reason) => {
                self.unreadable = Some(Unreadable {
                    text: self.input(List::Quests).read(cx).text().to_owned(),
                    reason: reason.into(),
                });
                cx.notify();
            }
        }
    }

    fn refocus(&self, list: List, cx: &App) -> impl Fn(bool, &mut Window, &mut App) + 'static {
        let focus = self.input(list).focus_handle(cx);
        move |emptied, window, cx| {
            if emptied {
                window.focus(&focus, cx);
            }
        }
    }

    fn drops(
        &self,
        theme: &Theme,
        automation: &Automation,
        split: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let layout = theme.layout;
        let state = Rc::new(automation.drops());
        let on = state.config.enabled;
        let switching = automation.clone();
        let switch = Switch::new("drops-enabled", "Drops", on).on_toggle(move |on, _, _| {
            switching.update_drops(|state| state.config.enabled = on);
        });
        let listed = (!state.items.is_empty()).then(|| {
            let (marking, removing, editing, refocus) = (
                automation.clone(),
                automation.clone(),
                automation.clone(),
                self.refocus(List::Drops, cx),
            );
            let (marked, edited, removed) = (state.clone(), state.clone(), state.clone());
            Chips::new("drops", "Drops", state.items.iter().map(item_label))
                .scrollable(split)
                .disabled(!on)
                .marked(
                    Icon::Bell,
                    Icon::BellRing,
                    "Beep",
                    state.items.iter().map(|query| state.rings(query)),
                )
                .on_mark(move |index, on, _, _| {
                    marking.update_drops(|state| state.set_sound(&marked.items[index], on));
                })
                .on_edit(move |index, text, _, _| {
                    let query = &edited.items[index];
                    let replacements = items(&text);
                    editing.update_drops(|state| {
                        let rang = state.rings(query);
                        let (old, new) = replace_items(&mut state.items, query, replacements);
                        if let Some(old) = old {
                            state.set_sound(&old, false);
                        }
                        for query in new.iter().filter(|_| rang) {
                            state.set_sound(query, true);
                        }
                    });
                })
                .on_remove(move |index, window, cx| {
                    let left = removing.update_drops(|state| {
                        state.unregister(std::slice::from_ref(&removed.items[index]));
                    });
                    refocus(left.items.is_empty(), window, cx);
                })
                .end_slot(self.clear_button(List::Drops, cx))
                .into_any_element()
        });
        let from_quests: Vec<_> = automation
            .quest_items()
            .into_iter()
            .map(|name| ItemQuery::Name(name.into()))
            .filter(|query| !state.items.iter().any(|listed| listed.same(query)))
            .collect();
        let derived = (!from_quests.is_empty()).then(|| {
            let marking = automation.clone();
            Chips::new(
                "quest-drops",
                "From your quests",
                from_quests.iter().map(item_label),
            )
            .scrollable(split)
            .disabled(!on)
            .marked(
                Icon::Bell,
                Icon::BellRing,
                "Beep",
                from_quests.iter().map(|query| state.rings(query)),
            )
            .on_mark(move |index, on, _, _| {
                marking.update_drops(|state| state.set_sound(&from_quests[index], on));
            })
            .into_any_element()
        });
        let quests = automation.quests();
        let settled = matches!(self.pickup, Pickup::Idle);
        let taken = div()
            .grid()
            .grid_cols_max_content(2)
            .gap_x(layout.space(3.0))
            .children(Taken::ALL.into_iter().map(|taken| {
                let (automation, this) = (automation.clone(), cx.weak_entity());
                Checkbox::new(
                    ("quests-take", taken as usize),
                    taken.label(),
                    checked(*taken.flag(&mut quests.config.clone())),
                )
                .disabled(!on || !settled)
                .on_toggle(move |on, _, cx| {
                    if on {
                        let _ = this.update(cx, |this, cx| {
                            this.change_quests(QuestChange::Take(taken), cx)
                        });
                    } else {
                        automation.update_quests(|state| *taken.flag(&mut state.config) = false);
                    }
                })
            }));
        let status = matches!(self.pickup, Pickup::Checking { .. })
            .then(|| ("Checking drops…".into(), theme.muted_foreground));
        let field = self.list_field(
            List::Drops,
            on,
            note(List::Drops.note(), on, theme),
            listed.is_some() || derived.is_some(),
            cx,
        );
        [
            section(
                "Drops",
                "Picks up the drops you list.",
                status,
                switch.hide_label(),
                theme,
            )
            .into_any_element(),
            field,
        ]
        .into_iter()
        .chain(listed)
        .chain([choices_row(layout, "From quests", on, taken).into_any_element()])
        .chain(derived)
        .chain([
            unlisted_drops_policy(theme, automation, state.config, self.unlisted, cx)
                .into_any_element(),
        ])
        .collect()
    }

    fn quests(
        &self,
        theme: &Theme,
        automation: &Automation,
        split: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let typography = theme.typography;
        let state = automation.quests();
        let on = state.config.enabled;
        let checking = !matches!(self.pickup, Pickup::Idle);
        let switching = automation.clone();
        let switch = Switch::new("quests-enabled", "Quests", on).on_toggle(move |on, _, _| {
            switching.update_quests(|state| state.config.enabled = on);
        });
        let chips = (!state.quests.is_empty()).then(|| {
            let (removing, refocus) = (automation.clone(), self.refocus(List::Quests, cx));
            let editing = cx.weak_entity();
            let quests = Rc::new(state.quests);
            let edited = quests.clone();
            Chips::new("quests", "Quests", quests.iter().map(quest_label))
                .scrollable(split)
                .disabled(!on)
                .when(!checking, |chips| {
                    chips.on_edit(move |index, text, _, cx| {
                        let _ = editing.update(cx, |this, cx| {
                            this.edit_quest(edited[index].quest_id, text, cx)
                        });
                    })
                })
                .on_remove(move |index, window, cx| {
                    let left = removing.update_quests(|state| {
                        state.unregister(&[quests[index].quest_id]);
                    });
                    refocus(left.quests.is_empty(), window, cx);
                })
                .end_slot(self.clear_button(List::Quests, cx))
                .into_any_element()
        });
        let message = match &self.unreadable {
            Some(unreadable) => div()
                .text_caption(typography)
                .text_color(theme.destructive)
                .child(unreadable.reason.clone()),
            None => note(List::Quests.note(), on, theme),
        };
        let field = self.list_field(List::Quests, on, message, chips.is_some(), cx);
        [
            section(
                "Quests",
                "Accepts listed quests and turns them in when done.",
                None,
                switch.hide_label(),
                theme,
            )
            .into_any_element(),
            field,
        ]
        .into_iter()
        .chain(chips)
        .collect()
    }

    fn boosts(
        &self,
        theme: &Theme,
        automation: &Automation,
        split: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let layout = theme.layout;
        let state = automation.boosts();
        let on = state.config.enabled;
        let switching = automation.clone();
        let switch = Switch::new("boosts-enabled", "Boosts", on).on_toggle(move |on, _, _| {
            switching.update_boosts(|state| state.config.enabled = on);
        });
        let fetch = Button::new("fetch-boosts", "Fetch…")
            .size(Size::Small)
            .variant(Variant::Ghost)
            .tooltip("Find boosts in your inventory and bank")
            .busy(matches!(
                self.fetch,
                Fetch::Finding { .. } | Fetch::Adding { .. }
            ))
            .on_click(cx.listener(|this, _, _, cx| this.fetch_boosts(cx)));
        let status = match &self.fetch {
            Fetch::Said(text, tone) => Some((text.clone(), theme.tone(*tone).2)),
            Fetch::Idle | Fetch::Finding { .. } | Fetch::Picking { .. } | Fetch::Adding { .. } => {
                None
            }
        };
        let chips = (!state.items.is_empty()).then(|| {
            let (removing, editing, refocus) = (
                automation.clone(),
                automation.clone(),
                self.refocus(List::Boosts, cx),
            );
            let listed = Rc::new(state.items);
            let edited = listed.clone();
            Chips::new("boosts", "Boosts", listed.iter().map(item_label))
                .scrollable(split)
                .disabled(!on)
                .on_edit(move |index, text, _, _| {
                    let replacements = items(&text);
                    editing.update_boosts(|state| {
                        replace_items(&mut state.items, &edited[index], replacements);
                    });
                })
                .on_remove(move |index, window, cx| {
                    let left = removing.update_boosts(|state| {
                        state.items.retain(|query| !query.same(&listed[index]));
                    });
                    refocus(left.items.is_empty(), window, cx);
                })
                .end_slot(self.clear_button(List::Boosts, cx))
                .into_any_element()
        });
        let field = self.list_field(
            List::Boosts,
            on,
            note(List::Boosts.note(), on, theme),
            chips.is_some(),
            cx,
        );
        [
            section(
                "Boosts",
                "Uses one of each kind when it runs out.",
                status,
                h_flex()
                    .gap(layout.space(2.5))
                    .child(fetch)
                    .child(switch.hide_label()),
                theme,
            )
            .into_any_element(),
            field,
        ]
        .into_iter()
        .chain(chips)
        .collect()
    }

    fn body(
        &self,
        theme: &Theme,
        automation: &Automation,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = window.viewport_size().width;
        let split = width >= theme.layout.split_forms;
        let column = |id: &'static str, scroll: &ScrollHandle, children: Vec<AnyElement>| {
            let content = v_flex().gap(theme.space(2.0));
            if !split {
                return content.children(children).into_any_element();
            }
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    content
                        .id(id)
                        .flex_1()
                        .min_h_0()
                        .p(theme.space(4.0))
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .child(mira_ui::nav::pane_start(scroll.clone()))
                        .children(children)
                        .child(mira_ui::nav::pane_end()),
                )
                .child(
                    Scrollbar::new(
                        SharedString::from(format!("{id}-scrollbar")),
                        scroll.clone(),
                    )
                    .persistent(),
                )
                .into_any_element()
        };
        let [first, second] = &self.columns;
        let drops = column(
            "drops-column",
            first,
            self.drops(theme, automation, split, cx),
        );
        let mut others = self.quests(theme, automation, split, cx);
        let divider = div()
            .flex_none()
            .my(theme.space(2.0))
            .h(px(1.0))
            .bg(theme.border);
        others.push(divider.into_any_element());
        others.extend(self.boosts(theme, automation, split, cx));
        let others = column("others-column", second, others);
        if split {
            theme.fill_columns(drops, others)
        } else {
            theme.form_columns(width, drops, others)
        }
    }

    fn fetch_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Dialog {
        let layout = theme.layout;
        let typography = theme.typography;
        let (found, picked, bank_loaded) = match &self.fetch {
            Fetch::Picking {
                found,
                picked,
                bank_loaded,
            } => (found.as_slice(), picked.as_slice(), *bank_loaded),
            _ => (&[][..], &[][..], true),
        };
        let listed = self
            .automation()
            .map(|automation| automation.boosts().items)
            .unwrap_or_default();
        let count = picked.iter().filter(|picked| **picked).count();
        let mut rows = v_flex().gap(layout.space(0.5));
        for (index, owned) in found.iter().enumerate() {
            if index == 0 || found[index - 1].kind != owned.kind {
                rows = rows.child(
                    div()
                        .when(index > 0, |kind| kind.pt(layout.space(2.0)))
                        .text_caption(typography)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(kind_name(owned.kind)),
                );
            }
            let already = is_listed(&listed, owned);
            let this = cx.weak_entity();
            let place = if already {
                "Listed"
            } else if owned.banked {
                "Bank"
            } else {
                ""
            };
            rows = rows.child(pick_row(
                Checkbox::new(
                    ("found-boost", index),
                    owned.name.clone(),
                    checked(already || picked.get(index).copied().unwrap_or(false)),
                )
                .disabled(already)
                .on_toggle(move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| this.pick(index, on, cx));
                }),
                Some(place),
                owned.quantity,
                theme,
            ));
        }
        let closing = cx.weak_entity();
        Dialog::new(
            "found-boosts",
            matches!(self.fetch, Fetch::Picking { .. }),
            "Add boosts you own",
        )
        .alert()
        .width(px(420.0))
        .description(if bank_loaded {
            "Adding one from your bank moves it to your inventory."
        } else {
            "Your bank didn't load. Only boosts in your inventory are shown."
        })
        .body(pick_list("found-boosts-list", rows))
        .action(
            Button::new("found-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.fetch = Fetch::Idle;
                cx.notify();
            })),
        )
        .action(
            Button::new("found-add", format!("Add {}", plural(count, "boost")))
                .variant(Variant::Primary)
                .disabled(count == 0)
                .on_click(cx.listener(|this, _, _, cx| this.add_picked(cx))),
        )
        .on_close(move |_, cx| {
            let _ = closing.update(cx, |this, cx| {
                this.fetch = Fetch::Idle;
                cx.notify();
            });
        })
    }

    fn pickup_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Dialog {
        let layout = theme.layout;
        let (change, waiting, picked) = match &self.pickup {
            Pickup::Asking {
                change,
                waiting,
                picked,
            } => (Some(change), waiting.as_slice(), picked.as_slice()),
            _ => (None, &[][..], &[][..]),
        };
        let (title, cause, action) = match change {
            Some(QuestChange::Take(Taken::Rewards)) => (
                "Turn on Rewards?".to_owned(),
                "Your listed quests reward these",
                "Turn on",
            ),
            Some(QuestChange::Take(Taken::Requirements)) => (
                "Turn on Requirements?".to_owned(),
                "Your listed quests need these",
                "Turn on",
            ),
            Some(QuestChange::Add(quests)) => (
                format!("Add {}?", plural(quests.len(), "quest")),
                "The quests you're adding reward or need these",
                "Add",
            ),
            Some(QuestChange::Edit(_, quest)) => (
                format!("Change to quest {}?", quest.quest_id),
                "That quest rewards or needs these",
                "Change",
            ),
            None => (String::new(), "", ""),
        };
        let this = cx.weak_entity();
        let rows = v_flex()
            .gap(layout.space(0.5))
            .children(waiting.iter().enumerate().map(|(index, waiting)| {
                let this = this.clone();
                pick_row(
                    Checkbox::new(
                        ("waiting-drop", index),
                        waiting.name.clone(),
                        checked(picked.get(index).copied().unwrap_or(false)),
                    )
                    .on_toggle(move |on, _, cx| {
                        let _ = this.update(cx, |this, cx| this.pick_waiting(index, on, cx));
                    }),
                    None,
                    waiting.quantity,
                    theme,
                )
            }));
        let closing = cx.weak_entity();
        Dialog::new("waiting-drops", change.is_some(), title)
            .alert()
            .width(px(420.0))
            .description(format!(
                "{cause}, and they're in the drop list now. Ticked ones are picked up right away. The rest stay where they are."
            ))
            .body(pick_list("waiting-drops-list", rows))
            .action(
                Button::new("waiting-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.pickup = Pickup::Idle;
                    cx.notify();
                })),
            )
            .action(
                Button::new("waiting-accept", action)
                    .variant(Variant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_pickup(cx))),
            )
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| {
                    this.pickup = Pickup::Idle;
                    cx.notify();
                });
            })
    }

    fn confirm_dialog(&self, targets: usize, cx: &mut Context<Self>) -> Dialog {
        let (title, body, action) = match self.confirm {
            Some(Confirm::CopyToAll) => (
                match targets {
                    0 => "No other tabs are running".to_owned(),
                    count => format!("Copy this environment to {}?", plural(count, "other tab")),
                },
                "This replaces lists and rules. Each tab keeps its own switches.",
                "Copy",
            ),
            Some(Confirm::Clear(list)) => (
                self.automation()
                    .map(|automation| list.clear_title(automation))
                    .unwrap_or_default(),
                "Rules and switches stay as they are.",
                "Clear",
            ),
            Some(Confirm::ClearAll) => (
                "Clear every list in this tab?".to_owned(),
                "This removes its drops, quests and boosts. Rules and switches stay as they are.",
                "Clear",
            ),
            None => (String::new(), "", ""),
        };
        let closing = cx.weak_entity();
        Dialog::new("environment-confirm", self.confirm.is_some(), title)
            .alert()
            .description(body)
            .action(
                Button::new("confirm-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.confirm = None;
                    cx.notify();
                })),
            )
            .action(
                Button::new("confirm-accept", action)
                    .disabled(self.confirm == Some(Confirm::CopyToAll) && targets == 0)
                    .variant(if self.confirm == Some(Confirm::CopyToAll) {
                        Variant::Primary
                    } else {
                        Variant::Danger
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.confirmed(cx))),
            )
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| {
                    this.confirm = None;
                    cx.notify();
                });
            })
    }
}

fn unlisted_drops_policy(
    theme: &Theme,
    automation: &Automation,
    mut config: drops::DropConfig,
    open: bool,
    cx: &mut Context<Environment>,
) -> Stateful<Div> {
    type Kind = (
        &'static str,
        &'static str,
        fn(&mut drops::DropConfig) -> &mut bool,
    );
    let kinds: [Kind; 4] = [
        ("drops-ac", "Free AC", |config| &mut config.accept_ac),
        ("drops-non-ac", "Free non-AC", |config| {
            &mut config.accept_non_ac
        }),
        ("drops-ac-member", "Member AC", |config| {
            &mut config.accept_ac_member_only
        }),
        ("drops-non-ac-member", "Member non-AC", |config| {
            &mut config.accept_non_ac_member_only
        }),
    ];
    let layout = theme.layout;
    let enabled = config.enabled;
    let kinds = div()
        .grid()
        .grid_cols_max_content(2)
        .gap_x(layout.space(3.0))
        .children(kinds.map(|(id, name, field)| {
            let automation = automation.clone();
            Checkbox::new(id, name, checked(*field(&mut config)))
                .disabled(!enabled)
                .on_toggle(move |on, _, _| {
                    automation.update_drops(|state| *field(&mut state.config) = on);
                })
        }));
    let rejecting = automation.clone();
    let reject = Checkbox::new(
        "drops-reject",
        "Everything else",
        checked(config.reject_others),
    )
    .disabled(!enabled)
    .on_toggle(move |on, _, _| {
        rejecting.update_drops(|state| state.config.reject_others = on);
    });
    let this = cx.weak_entity();
    let disclosure = Disclosure::new("unlisted-drops-toggle", "Unlisted drops", open).on_toggle(
        move |open, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.unlisted = open;
                cx.notify();
            });
        },
    );
    v_flex()
        .id("unlisted-drops-policy")
        .debug_selector(|| "unlisted-drops-policy".into())
        .gap(theme.space(2.0))
        .child(disclosure)
        .when(open, |policy| {
            policy
                .child(choices_row(layout, "Pick up", enabled, kinds))
                .child(choices_row(layout, "Reject", enabled, reject))
        })
}

fn pick_row(checkbox: Checkbox, tag: Option<&'static str>, quantity: i32, theme: &Theme) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    h_flex()
        .min_h(layout.control)
        .gap(layout.space(2.0))
        .child(div().flex_1().min_w_0().child(checkbox))
        .when_some(tag, |row, tag| {
            row.child(
                div()
                    .flex_none()
                    .w(px(48.0))
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(tag),
            )
        })
        .child(
            div()
                .flex_none()
                .w(px(40.0))
                .text_right()
                .text_caption(typography)
                .font_features(tabular())
                .text_color(theme.muted_foreground)
                .child(format!("×{quantity}")),
        )
}

fn pick_list(id: &'static str, rows: Div) -> Stateful<Div> {
    div()
        .id(id)
        .max_h(px(320.0))
        .m(-RING_ROOM)
        .p(RING_ROOM)
        .overflow_y_scroll()
        .child(rows)
}

fn clear(automation: &Automation, list: List) {
    match list {
        List::Drops => {
            automation.update_drops(drops::DropRegistryState::clear);
        }
        List::Quests => {
            automation.update_quests(|state| state.quests.clear());
        }
        List::Boosts => {
            automation.update_boosts(|state| state.items.clear());
        }
    }
}

fn replace_items(
    list: &mut Vec<ItemQuery>,
    query: &ItemQuery,
    new: Vec<ItemQuery>,
) -> (Option<ItemQuery>, Vec<ItemQuery>) {
    if new.is_empty() {
        return (None, Vec::new());
    }
    let index = list.iter().position(|item| item.same(query));
    let old = index.map(|index| list.remove(index));
    let index = index.unwrap_or(list.len());
    let mut added = Vec::new();
    for query in new {
        if !list.iter().any(|known| known.same(&query)) {
            list.insert(index + added.len(), query.clone());
            added.push(query);
        }
    }
    (old, added)
}

fn items(text: &str) -> Vec<ItemQuery> {
    text.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| match positive_id(entry) {
            Some(item_id) => ItemQuery::ItemId { item_id },
            None => ItemQuery::Name(entry.into()),
        })
        .collect()
}

fn read_quests(text: &str) -> (Vec<Registered>, Option<Unreadable>) {
    let mut quests = Vec::new();
    let mut left = Vec::new();
    let mut reason = None;
    for entry in text
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        match read_quest(entry) {
            Ok(quest) => quests.push(quest),
            Err(why) => {
                reason.get_or_insert(why);
                left.push(entry);
            }
        }
    }
    let unreadable = reason.map(|reason| Unreadable {
        text: left.join(", "),
        reason: reason.into(),
    });
    (quests, unreadable)
}

fn read_quest(entry: &str) -> Result<Registered, String> {
    let (quest, reward) = entry.split_once(':').unwrap_or((entry, ""));
    let quest_id = positive_id(quest).ok_or_else(|| format!("Not a quest ID: {}", quest.trim()))?;
    let reward = reward.trim();
    let reward_item_id = match reward {
        "" => None,
        reward => Some(positive_id(reward).ok_or_else(|| format!("Not an item ID: {reward}"))?),
    };
    Ok(Registered {
        quest_id,
        reward_item_id,
    })
}

fn item_label(query: &ItemQuery) -> SharedString {
    match query {
        ItemQuery::Name(name) => SharedString::new(name.as_str()),
        ItemQuery::ItemId { item_id } => item_id.to_string().into(),
    }
}

fn quest_label(registered: &Registered) -> SharedString {
    match registered.reward_item_id {
        Some(reward) => format!("{}:{reward}", registered.quest_id).into(),
        None => registered.quest_id.to_string().into(),
    }
}

fn is_listed(listed: &[ItemQuery], owned: &Owned) -> bool {
    let query = ItemQuery::Name(owned.name.as_str().into());
    listed.iter().any(|known| known.same(&query))
}

fn kind_name(kind: Boost) -> &'static str {
    match kind {
        Boost::Gold => "Gold",
        Boost::Xp => "Experience",
        Boost::Rep => "Reputation",
        Boost::ClassPoints => "Class points",
    }
}

fn checked(on: bool) -> CheckedState {
    if on {
        CheckedState::Checked
    } else {
        CheckedState::Unchecked
    }
}

impl Render for Environment {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        mira_ui::nav::set_scroll_root(&self.scroll, window, cx);
        let theme = cx.theme().clone();
        let targets = self.copy_targets(cx).len();
        let header = self.header("Environment", window, cx);
        let automation = self.automation().cloned();
        let clearable = automation.as_ref().is_some_and(|automation| {
            !(automation.drops().items.is_empty()
                && automation.quests().quests.is_empty()
                && automation.boosts().items.is_empty())
        });
        let body = match &automation {
            Some(automation) => self.body(&theme, automation, window, cx),
            None => shown_tab::unavailable(
                self.shown.as_ref(),
                "Open a tab to set its drops, quests and boosts.",
            ),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(FOCUS_SCOPE)
            .id("environment")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseSession, window, _| window.remove_window()))
            .on_action(cx.listener(Self::toggle_tab_menu))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(header.child(self.bulk_actions(targets > 0, clearable, window, cx)))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("environment-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(body),
                    )
                    .child(
                        Scrollbar::new("environment-scrollbar", self.scroll.clone()).persistent(),
                    ),
            )
            .child(self.fetch_dialog(&theme, cx))
            .child(self.pickup_dialog(&theme, cx))
            .child(self.confirm_dialog(targets, cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_support::{press, screen};

    fn open(cx: &mut TestAppContext) -> (Entity<Environment>, Automation, &mut VisualTestContext) {
        cx.update(mira_ui::init);
        let automation = Automation::default();
        let shown = automation.clone();
        let (environment, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let client = Client::empty_for_tests(&std::env::temp_dir(), cx);
            let mut environment = Environment::new(client, ToolTarget::Selected, window, cx);
            environment.shown = Some(ShownTab::fake("Alt 1", shown));
            environment
        });
        cx.run_until_parked();
        (environment, automation, cx)
    }

    #[gpui::test]
    fn copy_only_counts_and_updates_other_running_tabs(cx: &mut TestAppContext) {
        use crate::windows::PlayerView;
        let (environment, _, cx) = open(cx);
        cx.simulate_accessibility_activation();
        let (running, stopped) = cx.update(|window, cx| {
            let [source, running, stopped] =
                [(); 3].map(|_| cx.new(|cx| PlayerView::detached(window, cx)));
            source.read(cx).automation.update_quests(|state| {
                state.register([Registered {
                    quest_id: 6552,
                    reward_item_id: None,
                }])
            });
            environment.update(cx, |env, cx| {
                env.client.update(cx, |client, cx| {
                    for tab in [&source, &running, &stopped] {
                        client.hold(tab.clone(), window, cx);
                    }
                });
                env.retarget(ToolTarget::Pinned(source.entity_id()), cx);
                env.confirm = Some(Confirm::CopyToAll);
                cx.notify();
            });
            (running, stopped)
        });
        assert!(screen(cx).contains("Copy this environment to 2 other tabs?"));
        stopped.update(cx, |view, cx| {
            view.player_failed("Player stopped".into(), cx)
        });
        assert!(screen(cx).contains("Copy this environment to 1 other tab?"));
        environment.update(cx, |env, cx| env.confirmed(cx));
        cx.update(|_, cx| {
            assert_eq!(
                running.read(cx).automation.quests().quests[0].quest_id,
                6552
            );
            assert!(stopped.read(cx).automation.quests().quests.is_empty());
        });
    }

    #[gpui::test]
    fn a_boost_search_can_only_report_no_matches_after_both_lists_load(cx: &mut TestAppContext) {
        let (environment, _, cx) = open(cx);
        environment.read_with(cx, |env, _| {
            assert!(matches!(
                env.offer(Fetched::All(vec![])),
                Fetch::Said(_, Tone::Neutral)
            ));
            for result in [Fetched::NotReady, Fetched::InventoryOnly(vec![])] {
                assert!(matches!(env.offer(result), Fetch::Said(_, Tone::Warning)));
            }
        });
    }

    #[gpui::test]
    fn a_drop_check_keeps_the_quest_field_ready_for_the_next_id(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        focus(&environment, List::Quests, cx);
        environment.update(cx, |env, cx| {
            env.pickup = Pickup::Checking {
                _reply: Task::ready(()),
                change: QuestChange::Take(Taken::Rewards),
            };
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_input("6552");
        press(cx, "enter");
        assert!(automation.quests().quests.is_empty());
        assert_eq!(field(&environment, List::Quests, cx), "6552");
        environment.update(cx, |env, cx| {
            env.pickup = Pickup::Idle;
            cx.notify();
        });
        cx.run_until_parked();
        press(cx, "enter");
        assert_eq!(automation.quests().quests[0].quest_id, 6552);
    }

    #[gpui::test]
    fn an_edit_finishing_during_a_drop_check_warns_without_replacing_the_check(
        cx: &mut TestAppContext,
    ) {
        let (environment, _, cx) = open(cx);
        environment.update(cx, |env, cx| {
            env.pickup = Pickup::Checking {
                _reply: Task::ready(()),
                change: QuestChange::Take(Taken::Rewards),
            };
            env.edit_quest(6552, "6552:45230".into(), cx);
            assert!(matches!(env.pickup, Pickup::Checking { .. }));
        });
        assert!(reason(&environment, cx).is_some());
    }

    #[gpui::test]
    fn the_tab_menu_shortcut_waits_for_a_confirmation(cx: &mut TestAppContext) {
        let (environment, _, cx) = open(cx);
        cx.update(|_, cx| {
            let folder = crate::test_support::scratch("environment-tab-menu");
            crate::settings::init(folder.join("settings.json"), cx);
            crate::windows::shortcuts::apply(cx);
        });
        focus(&environment, List::ALL[0], cx);
        let confirm = |confirm, cx: &mut VisualTestContext| {
            environment.update(cx, |environment, cx| {
                environment.confirm = confirm;
                cx.notify();
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("cmd-k");
            cx.run_until_parked();
            cx.debug_bounds("menu-panel").is_some()
        };
        assert!(!confirm(Some(Confirm::ClearAll), cx));
        assert!(confirm(None, cx));
    }

    #[gpui::test]
    fn a_pinned_tool_keeps_drafts_and_rebinds_after_replacing_the_player(cx: &mut TestAppContext) {
        use crate::ruffle::Runtime;

        let (environment, _, cx) = open(cx);
        let tab = cx.update(|window, cx| {
            let tab = cx.new(|cx| super::super::PlayerView::detached(window, cx));
            environment.update(cx, |env, cx| {
                env.client
                    .update(cx, |client, cx| client.hold(tab.clone(), window, cx));
                env.target = ToolTarget::Pinned(tab.entity_id());
                env.show(cx);
                env.input(List::Quests)
                    .update(cx, |input, cx| input.set_text("123", cx));
                env.change_quests(QuestChange::Take(Taken::Rewards), cx);
            });
            tab
        });
        let (replacement, messages) = Runtime::observed();
        tab.update(cx, |tab, cx| {
            tab.session.stop();
            tab.session = replacement;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(field(&environment, List::Quests, cx), "123");
        environment.update(cx, |env, cx| {
            assert_eq!(env.target, ToolTarget::Pinned(tab.entity_id()));
            assert!(env.shown.as_ref().unwrap().available());
            assert!(matches!(env.pickup, Pickup::Idle));
            env.change_quests(QuestChange::Take(Taken::Rewards), cx);
        });
        assert!(messages.try_iter().any(|msg| matches!(
            msg,
            crate::ruffle::Msg::Command(Command::QuestPickups { .. })
        )));
    }

    #[gpui::test]
    fn player_failure_discards_a_buffered_pickup_reply(cx: &mut TestAppContext) {
        use crate::ruffle::{Msg, Runtime};
        let (environment, _, cx) = open(cx);
        let (session, player) = Runtime::observed();
        let tab = cx.update(|window, cx| {
            let tab = cx.new(|cx| super::super::PlayerView::detached(window, cx));
            tab.update(cx, |tab, _| tab.session = session);
            environment.update(cx, |environment, cx| {
                environment
                    .client
                    .update(cx, |client, cx| client.hold(tab.clone(), window, cx));
                environment.show(cx);
                environment.change_quests(QuestChange::Take(Taken::Rewards), cx);
            });
            tab
        });
        let reply = player
            .try_iter()
            .find_map(|msg| match msg {
                Msg::Command(Command::QuestPickups { waiting, .. }) => Some(waiting),
                _ => None,
            })
            .expect("the player was asked about quest pickups");
        tab.update(cx, |tab, _| {
            reply.try_send(Ok(Vec::new())).unwrap();
            tab.session.exit.fail("Player stopped");
        });
        cx.run_until_parked();
        assert!(environment.read_with(cx, |env, _| matches!(env.pickup, Pickup::Idle)));
        assert!(!tab.read_with(cx, |tab, _| tab.automation.quests().config.accept_rewards));
    }

    fn focus(environment: &Entity<Environment>, list: List, cx: &mut VisualTestContext) {
        let input = environment.read_with(cx, |environment, _| environment.input(list).clone());
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        cx.run_until_parked();
    }

    fn field(environment: &Entity<Environment>, list: List, cx: &mut VisualTestContext) -> String {
        environment.read_with(cx, |environment, cx| {
            environment.input(list).read(cx).text().to_owned()
        })
    }

    fn reason(environment: &Entity<Environment>, cx: &mut VisualTestContext) -> Option<String> {
        environment.read_with(cx, |environment, _| {
            environment
                .unreadable
                .as_ref()
                .map(|unreadable| unreadable.reason.to_string())
        })
    }

    #[gpui::test]
    fn reopening_the_tool_routes_edits_to_the_new_target(cx: &mut TestAppContext) {
        use crate::windows::{PlayerView, single_window};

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

        cx.update(|cx| super::open(client.clone(), ToolTarget::Pinned(alt.entity_id()), cx));
        cx.run_until_parked();
        let handle = cx
            .update(|cx| single_window::shown::<Environment>(cx))
            .unwrap();
        let environment = handle.root(cx).unwrap();
        let mut tool = VisualTestContext::from_window(handle.into(), cx);
        let add = |name, tool: &mut VisualTestContext| {
            focus(&environment, List::Drops, tool);
            tool.simulate_input(name);
            press(tool, "enter");
        };
        add("Gem", &mut tool);
        cx.update(|cx| super::open(client, ToolTarget::Selected, cx));
        cx.run_until_parked();
        add("Ore", &mut tool);

        let drops = |tab: &Entity<PlayerView>| {
            tab.read_with(cx, |tab, _| tab.automation.drops().items.clone())
        };
        assert_eq!(drops(&alt), [ItemQuery::Name("Gem".into())]);
        assert_eq!(drops(&main), [ItemQuery::Name("Ore".into())]);
    }

    #[gpui::test]
    fn pasted_quests_are_added_and_unreadable_ones_stay_with_the_reason(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        focus(&environment, List::Quests, cx);
        cx.simulate_input("2857, 6552:45230, abc");
        press(cx, "enter");
        let quest = |quest_id, reward_item_id| Registered {
            quest_id,
            reward_item_id,
        };
        assert_eq!(
            automation.quests().quests,
            [quest(2857, None), quest(6552, Some(45230))]
        );
        assert_eq!(field(&environment, List::Quests, cx), "abc");
        assert_eq!(
            reason(&environment, cx).as_deref(),
            Some("Not a quest ID: abc")
        );

        cx.simulate_input("d");
        assert_eq!(reason(&environment, cx), None);

        press(cx, "escape");
        cx.simulate_input("4432:x");
        press(cx, "enter");
        assert_eq!(
            reason(&environment, cx).as_deref(),
            Some("Not an item ID: x")
        );
        assert_eq!(automation.quests().quests.len(), 2);
    }

    #[gpui::test]
    fn drops_take_names_and_ids_on_return_or_leaving_the_field(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        focus(&environment, List::Drops, cx);
        cx.simulate_input("Tainted Gem, 18927");
        press(cx, "enter");
        cx.simulate_input("1234, tainted gem");
        let window_focus = environment.read_with(cx, |environment, _| environment.focus.clone());
        cx.update(|window, cx| window.focus(&window_focus, cx));
        cx.run_until_parked();
        assert_eq!(
            automation.drops().items,
            [
                ItemQuery::Name("Tainted Gem".into()),
                ItemQuery::ItemId { item_id: 18927 },
                ItemQuery::ItemId { item_id: 1234 },
            ]
        );
        assert_eq!(field(&environment, List::Drops, cx), "");

        focus(&environment, List::Drops, cx);
        cx.simulate_input("Void Aura");
        press(cx, "escape");
        assert_eq!(field(&environment, List::Drops, cx), "");
        assert_eq!(automation.drops().items.len(), 3);
    }

    #[gpui::test]
    fn removing_a_script_drop_keeps_the_one_added_after_it(cx: &mut TestAppContext) {
        let (environment, tab, cx) = open(cx);
        let run = crate::ids::RunId(1);
        tab.edit_drops(Some(run), |state| {
            register_items(&mut state.items, items("Gem"))
        });
        focus(&environment, List::Drops, cx);
        cx.simulate_input("Ore");
        for keys in ["enter", "tab", "cmd-left", "backspace"] {
            press(cx, keys);
        }
        assert_eq!(tab.drops().items, items("Ore"));
        tab.end_run(run);
        assert_eq!(tab.drops().items, items("Ore"));
    }

    #[gpui::test]
    fn a_list_whose_section_is_off_can_still_be_cleared(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        automation.update_boosts(|state| {
            register_items(&mut state.items, items("Gold Boost, XP Boost"));
            state.config.enabled = false;
        });
        let root = environment.update(cx, |environment, cx| {
            cx.notify();
            environment.focus.clone()
        });
        cx.update(|window, cx| window.focus(&root, cx));
        cx.run_until_parked();
        press(cx, "shift-tab");
        press(cx, "enter");
        assert_eq!(
            environment.read_with(cx, |env, _| env.confirm),
            Some(Confirm::Clear(List::Boosts))
        );
        for keys in ["tab", "enter"] {
            press(cx, keys);
        }
        assert!(automation.boosts().items.is_empty());
        assert!(!automation.boosts().config.enabled);
    }

    #[gpui::test]
    fn clear_all_in_the_title_bar_requires_confirmation_at_both_widths(cx: &mut TestAppContext) {
        for width in [WIDTH, MIN_WIDTH] {
            let (environment, automation, cx) = open(cx);
            automation.update_drops(|state| register_items(&mut state.items, items("Tainted Gem")));
            environment.update(cx, |_, cx| cx.notify());
            cx.simulate_resize(size(px(width), px(HEIGHT)));
            cx.run_until_parked();
            let actions = cx
                .debug_bounds("environment-actions")
                .expect("title bar actions");
            let layout = cx.update(|_, cx| cx.theme().layout);
            assert!(actions.bottom() <= layout.chrome);
            assert!(px(width) - actions.right() <= layout.space(2.0));
            cx.simulate_click(
                gpui::point(actions.right() - layout.space(3.0), actions.center().y),
                gpui::Modifiers::none(),
            );
            cx.run_until_parked();
            if px(width) < layout.split_forms {
                press(cx, "down");
                press(cx, "enter");
            }
            assert_eq!(
                environment.read_with(cx, |env, _| env.confirm),
                Some(Confirm::ClearAll),
                "Clear all at {width} px with actions at {actions:?}"
            );
            press(cx, "escape");
            assert!(environment.read_with(cx, |env, _| env.confirm.is_none()));
            assert_eq!(automation.drops().items, items("Tainted Gem"));
        }
    }

    #[gpui::test]
    fn unlisted_drops_start_open_only_for_a_tab_that_uses_them(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        let height = |cx: &mut VisualTestContext| {
            environment.update(cx, |environment, cx| environment.reset(cx));
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
            cx.debug_bounds("unlisted-drops-policy")
                .expect("policy")
                .size
                .height
        };
        let closed = height(cx);
        automation.update_drops(|state| state.config.reject_others = true);
        assert!(height(cx) > closed);
        automation.update_drops(|state| state.config.reject_others = false);
        assert_eq!(height(cx), closed);
    }

    #[gpui::test]
    fn a_long_drop_name_stays_inside_its_column(cx: &mut TestAppContext) {
        let (environment, automation, cx) = open(cx);
        automation.update_drops(|state| {
            register_items(&mut state.items, items(&"Tainted Gem ".repeat(12)))
        });
        environment.update(cx, |_, cx| cx.notify());
        cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
        cx.run_until_parked();
        let chip = cx.debug_bounds("chip-0").expect("drop chip");
        assert!(
            chip.right() <= px(WIDTH / 2.0),
            "chip ends at {:?}",
            chip.right()
        );
    }

    #[gpui::test]
    fn a_long_drop_list_scrolls_in_place_and_shows_the_chip_you_reach_or_add(
        cx: &mut TestAppContext,
    ) {
        let (environment, automation, cx) = open(cx);
        let names: Vec<String> = (1..=40).map(|n| format!("Legion Token {n}")).collect();
        automation.update_drops(|state| register_items(&mut state.items, items(&names.join(","))));
        environment.update(cx, |_, cx| cx.notify());
        cx.simulate_resize(size(px(WIDTH), px(HEIGHT)));
        cx.run_until_parked();
        let policy = cx.debug_bounds("unlisted-drops-policy").expect("policy");
        assert!(
            policy.bottom() <= px(HEIGHT),
            "policy ends at {:?}",
            policy.bottom()
        );
        let last = |cx: &mut VisualTestContext| cx.debug_bounds("chip-39").expect("last chip");
        assert!(last(cx).top() > policy.top());

        focus(&environment, List::Drops, cx);
        for keys in ["tab", "cmd-right"] {
            press(cx, keys);
        }
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(
            last(cx).bottom() <= policy.top(),
            "last chip ends at {:?}, policy starts at {:?}",
            last(cx).bottom(),
            policy.top()
        );

        press(cx, "cmd-left");
        focus(&environment, List::Drops, cx);
        cx.simulate_input("Void Aura");
        press(cx, "enter");
        let added = cx.debug_bounds("chip-40").expect("added chip");
        assert!(
            added.bottom() <= policy.top(),
            "added chip ends at {:?}, policy starts at {:?}",
            added.bottom(),
            policy.top()
        );
    }

    #[gpui::test]
    fn confirming_waiting_drops_holds_the_unticked_ones_and_applies_the_change(
        cx: &mut TestAppContext,
    ) {
        let (environment, automation, cx) = open(cx);
        let waiting = |item_id, name: &str| Waiting {
            item_id,
            name: name.into(),
            quantity: 1,
        };
        environment.update(cx, |environment, cx| {
            environment.pickup = Pickup::Asking {
                change: QuestChange::Take(Taken::Rewards),
                waiting: vec![waiting(4, "Prize"), waiting(5, "Gem")],
                picked: vec![true, true],
            };
            environment.pick_waiting(1, false, cx);
            environment.confirm_pickup(cx);
        });
        assert!(automation.quests().config.accept_rewards);
        assert_eq!(automation.drops().held, [5]);
    }

    #[test]
    fn edits_keep_their_place_and_merge_into_an_existing_entry() {
        let quest = |quest_id, reward_item_id| Registered {
            quest_id,
            reward_item_id,
        };
        let mut state = quests::QuestRegistryState {
            quests: vec![quest(1, None), quest(2, None), quest(3, None)],
            ..quests::QuestRegistryState::default()
        };
        QuestChange::Edit(3, quest(1, Some(9))).apply(&mut state);
        assert_eq!(state.quests, [quest(2, None), quest(1, Some(9))]);

        let pending = QuestChange::Edit(2, quest(4, None));
        state.unregister(&[2]);
        pending.apply(&mut state);
        assert_eq!(state.quests, [quest(1, Some(9))]);

        let mut drops = vec![
            ItemQuery::Name("Gem".into()),
            ItemQuery::Name("Ore".into()),
            ItemQuery::Name("Cape".into()),
        ];
        replace_items(
            &mut drops,
            &ItemQuery::Name("Gem".into()),
            items("Shard, 18927, ore"),
        );
        assert_eq!(
            drops,
            [
                ItemQuery::Name("Shard".into()),
                ItemQuery::ItemId { item_id: 18927 },
                ItemQuery::Name("Ore".into()),
                ItemQuery::Name("Cape".into()),
            ]
        );
    }
    fn snapshot_boosts(name: &str, width: f32, height: f32) {
        snapshot_form(name, width, height, &["f19"], |environment| {
            environment.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
            let found: Vec<Owned> = [
                ("Class Experience Boost! (20 min)", Boost::ClassPoints, true),
                (
                    "Class Experience Boost! (60 min)",
                    Boost::ClassPoints,
                    false,
                ),
                ("Gold Boost! (20 min)", Boost::Gold, false),
                ("Gold Boost! (1 hr)", Boost::Gold, true),
                ("Reputation Boost! (20 min)", Boost::Rep, false),
                ("Reputation Boost! (1 hr)", Boost::Rep, true),
                ("Experience Boost! (20 min)", Boost::Xp, false),
                ("Experience Boost! (1 hr)", Boost::Xp, false),
            ]
            .into_iter()
            .map(|(name, kind, banked)| Owned {
                name: name.into(),
                kind,
                quantity: 3,
                banked,
            })
            .collect();
            environment.fetch = Fetch::Picking {
                bank_loaded: true,
                picked: vec![false; found.len()],
                found,
            };
        });
    }

    fn snapshot_form(
        name: &str,
        width: f32,
        height: f32,
        keys: &[&'static str],
        configure: impl Fn(&mut Environment),
    ) {
        let folder = tempfile::tempdir().unwrap();
        let size = size(px(width), px(height));
        mira_ui::snapshot_after(name, size, keys, |window, cx| {
            cx.new(|cx| {
                let client = Client::empty_for_tests(folder.path(), cx);
                let mut environment = Environment::new(client, ToolTarget::Selected, window, cx);
                configure(&mut environment);
                environment
            })
        });
    }

    #[test]
    fn snapshot_no_tabs() {
        snapshot_form("environment-no-tabs", WIDTH, 360.0, &[], |_| {});
    }

    #[test]
    fn snapshot_unlisted_drops_policy() {
        let few =
            "Tainted Gem, Dark Crystal Shard, Essence of the Undead Legion Champion of Doomwood";
        let many = format!(
            "{few}, {}",
            (1..=40)
                .map(|n| format!("Legion Token {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        for (name, width, height, listed) in [
            ("environment-drops-empty", WIDTH, HEIGHT, ""),
            ("environment-drops", WIDTH, HEIGHT, few),
            ("environment-drops-many", WIDTH, HEIGHT, many.as_str()),
            (
                "environment-drops-many-short",
                WIDTH,
                MIN_HEIGHT,
                many.as_str(),
            ),
            ("environment-drops-split", 560.0, HEIGHT, few),
            ("environment-drops-min", MIN_WIDTH, MIN_HEIGHT, few),
        ] {
            snapshot_form(name, width, height, &[], |environment| {
                let automation = Automation::default();
                let used = !listed.is_empty();
                automation.update_drops(|state| {
                    register_items(&mut state.items, items(listed));
                    state.set_sound(&ItemQuery::Name("Tainted Gem".into()), true);
                    state.config.accept_ac_member_only = used;
                    state.config.accept_non_ac_member_only = used;
                });
                environment.unlisted = used;
                if used {
                    automation.update_quests(|state| state.config.accept_rewards = true);
                    automation
                        .report_quest_items(vec!["Legion Seal".into(), "Undead Essence".into()]);
                }
                environment.shown = Some(ShownTab::fake("Legion farming session", automation));
            });
        }
    }

    #[test]
    fn snapshot_found_boosts() {
        snapshot_boosts("environment-boosts-min", MIN_WIDTH, MIN_HEIGHT);
        snapshot_boosts("environment-boosts", WIDTH, HEIGHT);
    }

    #[gpui::test]
    fn cmd_w_closes_the_window_after_the_focused_field_goes_away(cx: &mut TestAppContext) {
        let folder = crate::test_support::scratch("environment");
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::windows::bind_keys(cx);
            let client = Client::empty_for_tests(&folder, cx);
            super::open(client, ToolTarget::Selected, cx);
        });
        cx.run_until_parked();
        let handle = cx
            .update(|cx| crate::windows::single_window::shown::<Environment>(cx))
            .unwrap();
        let environment = handle.root(cx).unwrap();
        let cx = VisualTestContext::from_window(handle.into(), cx).into_mut();
        environment.update(cx, |environment, cx| {
            environment.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
            cx.notify();
        });
        cx.run_until_parked();
        focus(&environment, List::Drops, cx);
        environment.update(cx, |environment, cx| {
            environment.shown = None;
            cx.notify();
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        assert!(cx.cx.update(|cx| cx.windows().is_empty()));
    }
}
