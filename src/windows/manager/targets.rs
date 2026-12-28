use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};

use gpui::{
    App, ClickEvent, Context, Div, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Pixels, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use mira_ui::{
    PointerCursor as _, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _, Axis, Step},
    primitives::{
        Align, Button, Checkbox, CheckedState, DropdownMenu, Icon, MenuItem, Scrollbar,
        button::{Size, Variant},
        small_icon, text_field,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Manager, RunPlan, Same, Scope,
    drag::{Over, Rows},
    join_names,
    picker::ROW,
    plural,
    run::RunDialog,
    view::{FADE, list_fade},
    with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::Setup},
    tabs::presence::{Login, Presence, Standing},
    windows::redacted,
};

const MENU_WIDTH: Pixels = px(200.0);
const MENU_HEIGHT: Pixels = px(320.0);

pub(super) enum Targets {
    One(AccountId),
    Many(Picks),
}

pub(super) struct Picks {
    scope: Scope,
    given: Vec<AccountId>,
    picked: HashSet<AccountId>,
    cursor: Option<AccountId>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    unseen: Cell<Option<usize>>,
}

impl Picks {
    pub(super) fn picked(&self) -> &HashSet<AccountId> {
        &self.picked
    }

    pub(super) fn new(scope: Scope, given: Vec<AccountId>, cx: &App) -> Self {
        Self {
            scope,
            picked: given.iter().cloned().collect(),
            given,
            cursor: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            unseen: Cell::new(None),
        }
    }

    fn reveal(&self, at: usize) {
        let Some(row) = self.scroll.bounds_for_item(at + 1) else {
            return;
        };
        let view = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        let (top, bottom) = (view.top() + FADE, view.bottom() - px(8.0));
        if row.top() + offset.y < top {
            offset.y = top - row.top();
        } else if row.bottom() + offset.y > bottom {
            offset.y = bottom - row.bottom();
        } else {
            return;
        }
        offset.y = offset.y.clamp(-self.scroll.max_offset().y, px(0.0));
        self.scroll.set_offset(offset);
    }
}

impl Targets {
    fn ids(&self, store: &AccountsStore) -> Vec<AccountId> {
        let picks = match self {
            Self::One(id) => return vec![id.clone()],
            Self::Many(picks) => picks,
        };
        let mut ids: Vec<AccountId> = store.accounts().iter().map(Account::id).collect();
        if let Scope::Setup(id) = picks.scope {
            let setup = store.setup(id);
            ids.retain(|id| setup.is_some_and(|setup| setup.members.contains(id)));
        }
        let within = ids.len();
        for id in &picks.given {
            if !ids[..within].contains(id) {
                ids.push(id.clone());
            }
        }
        ids
    }

    pub(super) fn same(&self) -> Same {
        match self {
            Self::One(_) => Same::Restart,
            Self::Many(_) => Same::Leave,
        }
    }

    fn picks(&self, id: &AccountId) -> bool {
        match self {
            Self::One(_) => true,
            Self::Many(picks) => picks.picked.contains(id),
        }
    }

    pub(super) fn missing(&self, store: &AccountsStore) -> &'static str {
        match self {
            Self::Many(_) => "Choose at least one account",
            Self::One(id) if store.account(id).is_some() => {
                "This account can't run scripts right now"
            }
            Self::One(_) => "This account was removed",
        }
    }

    pub(super) fn candidates<'a>(
        &self,
        presences: &'a HashMap<AccountId, Presence>,
        cx: &'a App,
    ) -> Vec<Candidate<'a>> {
        let store = AccountsStore::read(cx);
        self.ids(store)
            .into_iter()
            .filter_map(|id| {
                let account = store.account(&id)?;
                let presence = presences.get(&id).unwrap_or(&Presence::Closed(None));
                (!presence.broken()).then(|| Candidate {
                    picked: self.picks(&id),
                    id,
                    account,
                    presence,
                })
            })
            .collect()
    }
}

pub(super) struct Candidate<'a> {
    pub(super) id: AccountId,
    pub(super) account: &'a Account,
    pub(super) presence: &'a Presence,
    pub(super) picked: bool,
}

impl Candidate<'_> {
    fn online(&self) -> bool {
        self.presence
            .live()
            .is_some_and(|summary| summary.login == Login::Online)
    }

    fn ready(&self) -> bool {
        self.online() && !self.presence.has_work()
    }

    fn work(&self) -> Option<SharedString> {
        match self.presence {
            Presence::Waiting(waits) => waits.queued().map(|(name, _)| name.clone()),
            presence => {
                let summary = presence.live()?;
                if presence.busy_with().or(presence.queued()).is_some() {
                    return summary.name.clone();
                }
                let waiting = summary.script.waiting;
                (waiting > 0).then(|| format!("{waiting} queued").into())
            }
        }
    }

    fn note(&self, effect: Option<Effect>) -> Option<Note> {
        let changes = |text: SharedString| Some(Note { text, change: true });
        let stays = |text: SharedString| {
            Some(Note {
                text,
                change: false,
            })
        };
        match effect.filter(|_| self.picked) {
            Some(Effect::Opens) => changes("Opens first".into()),
            Some(Effect::LogsIn) => changes("Logs in first".into()),
            Some(Effect::Stops) => changes(match self.work() {
                Some(script) => format!("Stops {script}").into(),
                None => "Stops its script".into(),
            }),
            Some(Effect::Clears) => changes("Clears its queue".into()),
            Some(Effect::Stays) => stays("Already running".into()),
            _ if self.ready() => None,
            _ => stays(
                self.work()
                    .unwrap_or_else(|| self.presence.standing().label().into()),
            ),
        }
    }
}

struct Note {
    text: SharedString,
    change: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    Starts,
    Opens,
    LogsIn,
    Stops,
    Clears,
    Stays,
}

impl Effect {
    pub(super) fn of(plan: &RunPlan, presence: &Presence) -> Self {
        match plan {
            RunPlan::Leave => Self::Stays,
            RunPlan::Start(Some(_)) if presence.busy_with().is_some() => Self::Stops,
            RunPlan::Start(Some(_)) => Self::Clears,
            RunPlan::Start(None) | RunPlan::LogIn if !presence.opened() => Self::Opens,
            RunPlan::Start(None) | RunPlan::LogIn if presence.signed_out() => Self::LogsIn,
            RunPlan::Start(None) | RunPlan::LogIn => Self::Starts,
        }
    }
}

pub(super) fn all_stay(effects: &[Effect]) -> bool {
    !effects.is_empty() && effects.iter().all(|effect| *effect == Effect::Stays)
}

pub(super) fn effects_line(effects: &[Effect], first: &str) -> String {
    let count = |wanted: Effect| effects.iter().filter(|effect| **effect == wanted).count();
    let only = effects.len() == 1;
    let clause = |effect: Effect, one: &str, many: &dyn Fn(usize) -> String| {
        let count = count(effect);
        (count > 0).then(|| if only { one.to_owned() } else { many(count) })
    };
    let now: Vec<String> = [
        clause(Effect::Stops, "stops the current script", &|count| {
            format!("stops {}", plural(count, "script"))
        }),
        clause(Effect::Clears, "clears its queue", &|count| {
            format!("clears {}", plural(count, "queue"))
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    let before: Vec<String> = [
        clause(Effect::Opens, "opens the account", &|count| {
            format!("opens {}", plural(count, "account"))
        }),
        clause(Effect::LogsIn, "logs the account in", &|count| {
            format!("logs in {}", plural(count, "account"))
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    let running = match (count(Effect::Stays), effects.len()) {
        (0, _) => None,
        (1, 1) => Some(format!("{first} is already running this script.")),
        (2, 2) => Some("Both accounts are already running this script.".to_owned()),
        (all, total) if all == total => Some(format!(
            "All {all} accounts are already running this script."
        )),
        (1, _) => Some("1 account is already running this script.".to_owned()),
        (some, _) => Some(format!("{some} accounts are already running this script.")),
    };
    let first = if before.is_empty() { "" } else { " first" };
    let changes = if !now.is_empty() {
        let clauses: Vec<String> = now.into_iter().chain(before).collect();
        Some(format!("Running now {}{first}.", join_names(&clauses)))
    } else if !before.is_empty() {
        let clauses = super::super::capitalized(&join_names(&before));
        Some(format!("{clauses}{first}."))
    } else {
        None
    };
    let lines: Vec<String> = changes.into_iter().chain(running).collect();
    lines.join(" ")
}

struct Member {
    id: AccountId,
    name: SharedString,
    picked: bool,
    standing: Option<Standing>,
    note: Option<Note>,
    error: Option<&'static str>,
}

pub(super) struct Roster {
    quick: Option<QuickPicks>,
    members: Vec<Member>,
    empty: &'static str,
}

impl Roster {
    pub(super) fn of_setup(picks: &Picks, cx: &App) -> Self {
        let accounts = AccountsStore::read(cx).accounts().iter();
        Self {
            quick: None,
            members: accounts
                .map(|account| Member {
                    id: account.id(),
                    name: redacted::account(account, cx),
                    picked: picks.picked.contains(&account.id()),
                    standing: None,
                    note: None,
                    error: None,
                })
                .collect(),
            empty: "No accounts yet.",
        }
    }

    pub(super) fn of_run(
        run: &RunDialog,
        picks: &Picks,
        candidates: &[Candidate],
        effects: &HashMap<AccountId, Effect>,
        cx: &App,
    ) -> Self {
        let members = candidates
            .iter()
            .map(|candidate| Member {
                id: candidate.id.clone(),
                name: redacted::account(candidate.account, cx),
                picked: candidate.picked,
                standing: Some(candidate.presence.standing()),
                note: candidate.note(effects.get(&candidate.id).copied()),
                error: run.failures.get(&candidate.id).copied(),
            })
            .collect();
        Self {
            quick: Some(QuickPicks::of(candidates, picks.scope, cx)),
            members,
            empty: "No accounts here can run scripts.",
        }
    }
}

struct Quick {
    label: SharedString,
    accounts: HashSet<AccountId>,
}

struct QuickPicks {
    states: [Quick; 2],
    setups: Vec<Quick>,
}

impl QuickPicks {
    fn of(candidates: &[Candidate], scope: Scope, cx: &App) -> Self {
        let quick = |label: SharedString, takes: &dyn Fn(&Candidate) -> bool| Quick {
            label,
            accounts: candidates
                .iter()
                .filter(|candidate| takes(candidate))
                .map(|candidate| candidate.id.clone())
                .collect(),
        };
        let setups: &[Setup] = match scope {
            Scope::All => AccountsStore::read(cx).setups(),
            Scope::Setup(_) => &[],
        };
        Self {
            states: [
                quick("Ready to run".into(), &|candidate| candidate.ready()),
                quick("Online".into(), &|candidate| candidate.online()),
            ],
            setups: setups
                .iter()
                .map(|setup| {
                    quick(
                        redacted::setup(setup.id(), setup.name.clone(), cx),
                        &|candidate| setup.members.contains(&candidate.id),
                    )
                })
                .filter(|setup| !setup.accounts.is_empty())
                .collect(),
        }
    }

    fn items(&self, manager: &WeakEntity<Manager>, theme: &Theme) -> Vec<MenuItem> {
        let item = |quick: &Quick| {
            let (manager, accounts) = (manager.clone(), quick.accounts.clone());
            MenuItem::action(quick.label.clone(), move |_, cx| {
                let _ =
                    manager.update(cx, |manager, cx| manager.pick_targets(accounts.clone(), cx));
            })
            .disabled(quick.accounts.is_empty())
            .end_slot(
                div()
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(quick.accounts.len().to_string()),
            )
        };
        let mut items: Vec<MenuItem> = self.states.iter().map(item).collect();
        if !self.setups.is_empty() {
            items.extend([MenuItem::separator(), MenuItem::header("Setups")]);
            items.extend(self.setups.iter().map(item));
        }
        items
    }
}

impl Manager {
    fn picks(&self) -> Option<&Picks> {
        if let Some(form) = self.setup_form.as_ref().filter(|form| form.open) {
            return Some(&form.members);
        }
        match &self.run.as_ref()?.targets {
            Targets::Many(picks) => Some(picks),
            Targets::One(_) => None,
        }
    }

    fn picks_mut(&mut self) -> Option<&mut Picks> {
        if let Some(form) = self.setup_form.as_mut().filter(|form| form.open) {
            form.error = None;
            return Some(&mut form.members);
        }
        match &mut self.run.as_mut()?.targets {
            Targets::Many(picks) => Some(picks),
            Targets::One(_) => None,
        }
    }

    pub(super) fn picked_targets(&self) -> Option<&HashSet<AccountId>> {
        Some(&self.picks()?.picked)
    }

    pub(super) fn pick_targets(&mut self, picked: HashSet<AccountId>, cx: &mut Context<Self>) {
        if let Some(picks) = self.picks_mut() {
            picks.picked = picked;
            cx.notify();
        }
    }

    pub(super) fn drag_targets(
        &mut self,
        from: AccountId,
        picked: HashSet<AccountId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(picks) = self.picks_mut() {
            picks.cursor = Some(from);
        }
        self.pick_targets(picked, cx);
    }

    pub(super) fn pick_free(&mut self, shown: &[AccountId], cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let Some(run) = &self.run else {
            return;
        };
        let everyone = run.targets.candidates(&presences, cx);
        let free = |among: &dyn Fn(&Candidate) -> bool| {
            let ids = |takes: fn(&Candidate) -> bool| -> HashSet<AccountId> {
                let taken = everyone.iter().filter(|each| among(each) && takes(each));
                taken.map(|each| each.id.clone()).collect()
            };
            let ready = ids(|each| each.ready());
            if ready.is_empty() {
                ids(|each| !each.presence.opened())
            } else {
                ready
            }
        };
        let mut picked = free(&|each| shown.contains(&each.id));
        if picked.is_empty() {
            picked = free(&|_| true);
        }
        self.pick_targets(picked, cx);
    }

    pub(super) fn offered(&self, cx: &App) -> Vec<AccountId> {
        if self.setup_form.as_ref().is_some_and(|form| form.open) {
            let accounts = AccountsStore::read(cx).accounts();
            return accounts.iter().map(Account::id).collect();
        }
        let presences = self.presences(cx);
        let Some(run) = &self.run else {
            return Vec::new();
        };
        let candidates = run.targets.candidates(&presences, cx).into_iter();
        candidates.map(|candidate| candidate.id).collect()
    }

    pub(super) fn keep_failed(&mut self, failed: HashSet<AccountId>, cx: &mut Context<Self>) {
        let first = self.offered(cx).iter().position(|id| failed.contains(id));
        if let Some(picks) = self.picks() {
            picks.unseen.set(first);
        }
        self.pick_targets(failed, cx);
    }

    fn click_target(&mut self, id: AccountId, extend: bool, cx: &mut Context<Self>) {
        let order = if extend { self.offered(cx) } else { Vec::new() };
        let Some(picks) = self.picks_mut() else {
            return;
        };
        cx.notify();
        let at = |wanted: &AccountId| order.iter().position(|id| id == wanted);
        if let (Some(from), Some(to)) = (picks.cursor.as_ref().and_then(at), at(&id)) {
            let through = order[from.min(to)..=from.max(to)].iter().cloned();
            picks.picked.extend(through);
            return;
        }
        if !picks.picked.remove(&id) {
            picks.picked.insert(id.clone());
        }
        picks.cursor = Some(id);
    }

    fn targets_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let focused = |picks: &&Picks| picks.focus.is_focused(window);
        if self.picks().filter(focused).is_none() {
            return;
        }
        let toggle = event.keystroke.key == "space" && !event.keystroke.modifiers.modified();
        let step = Step::extending(event, Axis::Vertical);
        if !toggle && step.is_none() {
            return;
        }
        cx.stop_propagation();
        let order = self.offered(cx);
        let Some(picks) = self.picks_mut() else {
            return;
        };
        let at = picks
            .cursor
            .as_ref()
            .and_then(|cursor| order.iter().position(|id| id == cursor));
        let Some((step, extend)) = step else {
            if let Some(id) = at.or(Some(0)).and_then(|at| order.get(at)) {
                self.click_target(id.clone(), false, cx);
            }
            return;
        };
        let from = at.unwrap_or(0);
        let Some(to) = nav::step(Some(from), order.len(), step, false, |_| true) else {
            return;
        };
        if extend {
            let through = order[from.min(to)..=from.max(to)].iter().cloned();
            picks.picked.extend(through);
        }
        picks.cursor = Some(order[to].clone());
        picks.reveal(to);
        cx.notify();
    }

    pub(super) fn account_list(
        &self,
        theme: &Theme,
        picks: &Picks,
        roster: Roster,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Roster {
            quick,
            members,
            empty,
        } = roster;
        let head = targets_head(theme, quick, &members, cx);
        let list = if members.is_empty() {
            div()
                .py(theme.space(2.0))
                .px(theme.space(4.0))
                .text_size(super::overview::small(theme))
                .text_color(theme.muted_foreground)
                .child(empty)
                .into_any_element()
        } else {
            self.target_rows(theme, picks, members, window, cx)
                .into_any_element()
        };
        v_flex().size_full().min_h_0().child(head).child(list)
    }

    fn target_rows(
        &self,
        theme: &Theme,
        picks: &Picks,
        members: Vec<Member>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let keyboard = nav::keyboard_focused(&picks.focus, window, cx);
        let cursor = picks
            .cursor
            .as_ref()
            .and_then(|cursor| members.iter().position(|member| member.id == *cursor))
            .unwrap_or(0);
        let layer = self.dragging_targets().then(|| {
            let rows = Rows {
                scroll: picks.scroll.clone(),
                ids: members.iter().map(|member| member.id.clone()).collect(),
                first: 1,
            };
            self.drag_layer(rows, cx)
        });
        let hint = div()
            .flex_none()
            .pl(theme.space(4.0) + theme.layout.check)
            .pr(theme.space(2.0))
            .pb(theme.space(1.0))
            .text_caption(theme.typography)
            .text_color(theme.muted_foreground)
            .child("Drag down the list to pick several.");
        let rows: Vec<_> = members
            .into_iter()
            .enumerate()
            .map(|(at, member)| {
                target_row(
                    theme,
                    member,
                    &picks.scroll,
                    (at == cursor).then_some(&picks.focus),
                    keyboard && at == cursor,
                    window,
                    cx,
                )
            })
            .collect();
        if let Some(at) = picks.unseen.take() {
            let manager = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = manager.update(cx, |manager, cx| {
                    if let Some(picks) = manager.picks() {
                        picks.reveal(at);
                        cx.notify();
                    }
                });
            });
        }
        let scrolled = -picks.scroll.offset().y;
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("accounts-list")
                    .role(Role::ListBox)
                    .aria_label("Accounts")
                    .track_focus(&picks.focus.clone().tab_stop(true))
                    .on_key_down(cx.listener(Self::targets_key))
                    .on_action(cx.listener(|this, _: &text_field::SelectAll, _, cx| {
                        let all = this.offered(cx).into_iter().collect();
                        this.pick_targets(all, cx);
                    }))
                    .flex()
                    .flex_col()
                    .size_full()
                    .pt(theme.space(1.0))
                    .px(theme.space(2.0))
                    .pb(theme.space(3.0))
                    .overflow_y_scroll()
                    .track_scroll(&picks.scroll)
                    .child(hint)
                    .children(rows),
            )
            .child(list_fade(theme.popover, scrolled))
            .children(layer)
            .child(Scrollbar::new("accounts-scrollbar", picks.scroll.clone()))
    }
}

pub(super) fn column_head(theme: &Theme) -> Div {
    h_flex()
        .flex_none()
        .min_h(theme.layout.control + theme.space(2.5))
        .pt(theme.space(2.5))
        .pl(theme.space(4.0))
        .pr(theme.space(4.0) - theme.space(1.5))
        .text_caption(theme.typography)
}

fn targets_head(
    theme: &Theme,
    quick: Option<QuickPicks>,
    members: &[Member],
    cx: &mut Context<Manager>,
) -> Div {
    let picked = members.iter().filter(|member| member.picked).count();
    let all: HashSet<AccountId> = members.iter().map(|member| member.id.clone()).collect();
    let state = match picked {
        0 => CheckedState::Unchecked,
        picked if picked == all.len() => CheckedState::Checked,
        _ => CheckedState::Indeterminate,
    };
    let label = format!("Accounts · {picked} of {}", all.len());
    let none = all.is_empty();
    let manager = cx.weak_entity();
    let menu_theme = theme.clone();
    column_head(theme)
        .font_features(tabular())
        .child(
            div().flex_1().min_w_0().whitespace_nowrap().child(
                Checkbox::new("all-accounts", label, state)
                    .muted(true)
                    .small()
                    .disabled(none)
                    .on_toggle(with(cx, move |this, on, cx| {
                        let picked = if on { all.clone() } else { HashSet::new() };
                        this.pick_targets(picked, cx);
                    })),
            ),
        )
        .children(quick.map(|quick| {
            DropdownMenu::new("run-select")
                .width(MENU_WIDTH)
                .max_height(MENU_HEIGHT)
                .align(Align::End)
                .disabled(none)
                .trigger(
                    Button::new("run-select-trigger", "Select")
                        .variant(Variant::Ghost)
                        .size(Size::XSmall)
                        .disabled(none)
                        .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
                )
                .items(move |_, _| quick.items(&manager, &menu_theme))
        }))
        .child(
            Button::new("clear-accounts", "Clear")
                .variant(Variant::Ghost)
                .size(Size::XSmall)
                .disabled(picked == 0)
                .on_click(cx.listener(|this, _, _, cx| this.pick_targets(HashSet::new(), cx))),
        )
}

fn target_row(
    theme: &Theme,
    member: Member,
    scroll: &ScrollHandle,
    owner: Option<&FocusHandle>,
    ring: bool,
    window: &Window,
    cx: &mut Context<Manager>,
) -> impl IntoElement + use<> {
    let key = SharedString::from(format!("target-{}", member.id.as_str()));
    let hover = theme.ghost_hover();
    let (id, from, scroll) = (member.id.clone(), member.id, scroll.clone());
    let described: Option<SharedString> = match (member.error, &member.note) {
        (Some(error), _) => Some(error.into()),
        (None, Some(note)) => Some(note.text.clone()),
        (None, None) => member.standing.map(|standing| standing.label().into()),
    };
    let state = if member.picked {
        CheckedState::Checked
    } else {
        CheckedState::Unchecked
    };
    v_flex()
        .id(key.clone())
        .debug_selector(move || key.to_string())
        .role(Role::ListBoxOption)
        .aria_label(member.name.clone())
        .when_some(described, |row, described| row.aria_description(described))
        .aria_selected(member.picked)
        .when_some(owner, |row, owner| {
            row.aria_active_descendant_of(owner, window)
        })
        .relative()
        .flex_none()
        .min_h(ROW)
        .justify_center()
        .px(theme.space(2.0))
        .rounded(theme.radius.small)
        .pointer_cursor(theme)
        .hover(move |row| row.bg(hover))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                if !event.modifiers.shift {
                    let from = from.clone();
                    this.press(Over::Targets { from }, &scroll, event, cx);
                }
            }),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.click_target(id.clone(), event.modifiers().shift, cx)
        }))
        .child(
            h_flex()
                .gap(theme.space(2.0))
                .font_weight(FontWeight::MEDIUM)
                .child(Checkbox::indicator(state, theme).align_with_text())
                .child(
                    div()
                        .flex_1()
                        .min_w(relative(0.4))
                        .truncate()
                        .child(member.name),
                )
                .children(member.note.map(|note| {
                    div()
                        .flex_initial()
                        .min_w_0()
                        .truncate()
                        .text_caption(theme.typography)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(if note.change {
                            theme.popover_foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(note.text)
                })),
        )
        .children(member.error.map(|error| {
            div()
                .pl(theme.layout.check + theme.space(2.0))
                .pb(theme.space(1.5))
                .text_caption(theme.typography)
                .text_color(theme.destructive)
                .child(error)
        }))
        .when(ring, |row| {
            row.child(theme.ring_around(theme.ring, theme.radius.small, px(0.0)))
        })
}

#[cfg(test)]
mod tests {
    use super::{Effect::*, *};

    #[test]
    fn the_effects_line_counts_what_a_run_changes_first() {
        let cases: [(&[Effect], &str); 13] = [
            (&[Starts], ""),
            (&[Stops], "Running now stops the current script."),
            (&[Clears], "Running now clears its queue."),
            (&[Opens], "Opens the account first."),
            (&[LogsIn], "Logs the account in first."),
            (&[Stays], "main is already running this script."),
            (&[Starts, Starts], ""),
            (&[Stops, Starts], "Running now stops 1 script."),
            (
                &[Stops, Stops, Opens],
                "Running now stops 2 scripts and opens 1 account first.",
            ),
            (
                &[Stops, Stops, Clears, Opens, Opens, LogsIn],
                "Running now stops 2 scripts, clears 1 queue, opens 2 accounts and logs in \
                 1 account first.",
            ),
            (
                &[Opens, Opens, Stays],
                "Opens 2 accounts first. 1 account is already running this script.",
            ),
            (
                &[Stays, Stays],
                "Both accounts are already running this script.",
            ),
            (
                &[Stays, Stays, Stays],
                "All 3 accounts are already running this script.",
            ),
        ];
        for (effects, says) in cases {
            assert_eq!(effects_line(effects, "main"), says);
        }
    }
}
