use std::{collections::HashSet, sync::Arc, time::Instant};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, MouseButton, NoAction,
    ParentElement as _, Pixels, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    PointerCursor as _, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _},
    primitives::{Dialog, Icon, Input, InputEvent, Scrollbar, ToggleGroup, ToggleItem, icon},
    theme::tabular,
    v_flex,
};

use super::{
    Manager, OpenSearch, Scope,
    overview::{can_launch, small},
    run::RunRequest,
    tab_of,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    fleet::view::{FleetSnapshot, SetupView},
    tabs::{presence::Presence, script_catalog},
    windows::{
        glance::{Glance, state},
        redacted,
    },
};

const CONTEXT: &str = "ManagerSearch";
const WIDTH: Pixels = px(540.0);
const RESULTS: Pixels = px(340.0);
const HEAD: Pixels = px(44.0);
const ROW: Pixels = px(30.0);

pub(super) fn bind_keys(cx: &mut App) {
    let field = format!("{CONTEXT} > Input");
    cx.bind_keys(["enter", "up", "down"].map(|key| KeyBinding::new(key, NoAction, Some(&field))));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Setups,
    Accounts,
    Actions,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Setups, Self::Accounts, Self::Actions];

    fn label(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Setups => "Setups",
            Self::Actions => "Actions",
        }
    }

    fn nothing(self, total: usize) -> &'static str {
        match self {
            Self::Accounts if total == 0 => "Add an account to launch it from here.",
            Self::Accounts => "No accounts match.",
            Self::Setups if total == 0 => "A setup runs scripts on a group of accounts.",
            Self::Setups => "No setups match.",
            Self::Actions => "No actions match.",
        }
    }
}

#[derive(Clone, PartialEq)]
enum Choice {
    Account(AccountId),
    Setup(SetupId),
    NewSetup,
    Run,
    LaunchAll,
    AddAccount,
}

struct Found {
    choice: Choice,
    name: SharedString,
    note: Option<SharedString>,
    status: Option<Glance>,
}

struct Section {
    kind: Kind,
    urgent: bool,
    total: usize,
    found: Vec<Found>,
}

pub(super) struct Search {
    pub(super) open: bool,
    query: Entity<Input>,
    only: Option<Kind>,
    picked: Option<Choice>,
    needed: HashSet<AccountId>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl Search {
    fn restart(&mut self) {
        self.picked = None;
        self.scroll.set_offset(Default::default());
    }

    fn sections(&self, fleet: &FleetSnapshot, cx: &App) -> [Section; 4] {
        let query = self.query.read(cx).text();
        let blank = query.trim().is_empty();
        let now = Instant::now();
        let accounts = AccountsStore::read(cx).accounts();
        let (urgent, rest): (Vec<_>, Vec<_>) = accounts
            .iter()
            .partition(|account| blank && self.needed.contains(&account.id()));
        [
            Section {
                kind: Kind::Accounts,
                urgent: true,
                total: urgent.len(),
                found: urgent
                    .into_iter()
                    .filter_map(|account| find_account(account, fleet, query, true, now, cx))
                    .collect(),
            },
            Section {
                kind: Kind::Setups,
                urgent: false,
                total: fleet.setups.len(),
                found: fleet
                    .setups
                    .iter()
                    .filter_map(|view| find_setup(view, query, cx))
                    .collect(),
            },
            Section {
                kind: Kind::Accounts,
                urgent: false,
                total: rest.len(),
                found: rest
                    .into_iter()
                    .filter_map(|account| find_account(account, fleet, query, false, now, cx))
                    .collect(),
            },
            Section {
                kind: Kind::Actions,
                urgent: false,
                total: ACTIONS.len(),
                found: ACTIONS
                    .into_iter()
                    .filter(|(choice, name)| {
                        let works = match choice {
                            Choice::Run => !accounts.is_empty(),
                            Choice::LaunchAll => closed(accounts, fleet).next().is_some(),
                            _ => true,
                        };
                        works && has_words([Some(*name)], query)
                    })
                    .map(|(choice, name)| Found {
                        choice,
                        name: name.into(),
                        note: None,
                        status: None,
                    })
                    .collect(),
            },
        ]
    }

    fn shows(&self, section: &Section) -> bool {
        !section.found.is_empty() && self.only.is_none_or(|only| only == section.kind)
    }

    fn highlighted<'a>(&self, sections: &'a [Section]) -> Option<&'a Choice> {
        let mut choices = sections
            .iter()
            .filter(|section| self.shows(section))
            .flat_map(|section| &section.found)
            .map(|found| &found.choice);
        let first = choices.clone().next();
        choices
            .find(|choice| self.picked.as_ref() == Some(*choice))
            .or(first)
    }

    fn step(&mut self, sections: &[Section], by: isize) {
        let mut rows = Vec::new();
        let mut child = 0;
        for section in sections.iter().filter(|section| self.shows(section)) {
            for (index, found) in section.found.iter().enumerate() {
                child += 1;
                let top = if index == 0 { child - 1 } else { child };
                rows.push((top, child, &found.choice));
            }
            child += 1;
        }
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let at = self
            .highlighted(sections)
            .and_then(|shown| rows.iter().position(|(.., choice)| *choice == shown))
            .unwrap_or(0);
        let (top, child, choice) = rows[at.saturating_add_signed(by).min(last)];
        self.scroll.scroll_to_item(if by < 0 { top } else { child });
        self.picked = Some(choice.clone());
    }
}

const ACTIONS: [(Choice, &str); 4] = [
    (Choice::NewSetup, "New setup"),
    (Choice::Run, "Run…"),
    (Choice::LaunchAll, "Launch all"),
    (Choice::AddAccount, "Add account"),
];

fn closed<'a>(
    accounts: &'a [Account],
    fleet: &'a FleetSnapshot,
) -> impl Iterator<Item = &'a Account> {
    accounts
        .iter()
        .filter(|account| can_launch(fleet.presence(&account.id())))
}

fn find_account(
    account: &Account,
    fleet: &FleetSnapshot,
    query: &str,
    urgent: bool,
    now: Instant,
    cx: &App,
) -> Option<Found> {
    let id = account.id();
    let presence = fleet.presence(&id).unwrap_or(&Presence::Closed(None));
    let needs_you = presence.standing().needs_you();
    let dialog = needs_you
        .then(|| tab_of(fleet, &id)?.active_dialog.as_ref())
        .flatten();
    let question = dialog.map(|dialog| dialog.request.message());
    let glance = Glance::of(presence, question, now);
    let live = presence.live();
    let place = live.and_then(|live| live.place.as_ref());
    let character = live.and_then(|live| live.character.as_ref());
    let level = character
        .and_then(|character| character.level)
        .map(|level| format!("level {level}"));
    let name = redacted::account(account, cx);
    let username = (!redacted::on(cx)).then_some(account.username.as_str());
    let texts = [
        Some(name.as_ref()),
        username,
        Some(glance.standing.label()),
        glance.step.as_deref(),
        glance.problem,
        glance.relogin,
        glance.script.as_deref(),
        place
            .and_then(|place| place.server.as_deref())
            .or(account.server.as_deref()),
        place.and_then(|place| place.area.as_deref()),
        place.and_then(|place| place.cell.as_deref()),
        character.and_then(|character| character.class.as_deref()),
        level.as_deref(),
    ];
    has_words(texts, query).then(|| {
        let (note, status) = if urgent && needs_you {
            (glance.first_detail_line(), None)
        } else {
            (glance.script.clone(), Some(glance))
        };
        Found {
            choice: Choice::Account(id),
            name,
            note,
            status,
        }
    })
}

fn find_setup(view: &SetupView, query: &str, cx: &App) -> Option<Found> {
    let setup = &view.setup;
    let steps: Vec<SharedString> = setup
        .queue
        .iter()
        .map(|step| script_catalog::name(&step.script, cx))
        .collect();
    let texts = std::iter::once(setup.name.as_str()).chain(steps.iter().map(|step| step.as_ref()));
    has_words(texts.map(Some), query).then(|| Found {
        choice: Choice::Setup(setup.id()),
        name: setup.name.clone().into(),
        note: Some(view.summary.clone().unwrap_or_else(|| "No script".into())),
        status: None,
    })
}

fn has_words<'a>(texts: impl IntoIterator<Item = Option<&'a str>>, query: &str) -> bool {
    let text = texts
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

impl Manager {
    pub(super) fn open_search(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| Input::new("Search", cx).plain());
        let typing = cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed)
                && let Some(search) = &mut this.search
            {
                search.restart();
                cx.notify();
            }
        });
        let fleet = self.fleet.read(cx).snapshot();
        self.search = Some(Search {
            open: true,
            query,
            only: None,
            picked: None,
            needed: fleet
                .accounts
                .iter()
                .filter(|(_, presence)| presence.standing().needs_you())
                .map(|(id, _)| id.clone())
                .collect(),
            scroll: ScrollHandle::new(),
            _typing: typing,
        });
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.open = false;
            cx.notify();
        }
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.close_search(cx);
        window.focus(&self.focus, cx);
        match choice {
            Choice::Account(id) => self.open_page(id, cx),
            Choice::Setup(id) => self.open_scope(Scope::Setup(id), cx),
            Choice::NewSetup => self.new_setup(Vec::new(), Vec::new(), window, cx),
            Choice::Run => self.open_run(RunRequest::All { shown: Vec::new() }, window, cx),
            Choice::LaunchAll => {
                let fleet = self.fleet.read(cx).snapshot().clone();
                let accounts = AccountsStore::read(cx).accounts();
                let targets = closed(accounts, &fleet).cloned().collect();
                self.launch(targets, cx);
            }
            Choice::AddAccount => self.edit(None, cx),
        }
    }

    fn search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let fleet = self.drawn_fleet(cx);
        let Some(search) = self.search.as_mut().filter(|search| search.open) else {
            return;
        };
        let sections = search.sections(&fleet, cx);
        match event.keystroke.key.as_str() {
            "up" => search.step(&sections, -1),
            "down" => search.step(&sections, 1),
            "enter" if event.is_held => {}
            "enter" => {
                if let Some(choice) = search.highlighted(&sections).cloned() {
                    self.choose(choice, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn search_dialog(
        &self,
        theme: &Theme,
        search: &Search,
        fleet: &Arc<FleetSnapshot>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.entity();
        let (theme, fleet) = (theme.clone(), fleet.clone());
        let close = cx.listener(|this, _: &(), _, cx| this.close_search(cx));
        Dialog::palette("search", search.open, "Search", move |window, cx| {
            this.update(cx, |this, cx| {
                this.search_content(&theme, &fleet, window, cx)
            })
        })
        .width(WIDTH)
        .on_close(move |window, cx| close(&(), window, cx))
    }

    fn search_content(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(search) = &self.search else {
            return div().into_any_element();
        };
        let sections = search.sections(fleet, cx);
        let highlighted = search.highlighted(&sections).cloned();
        nav::set_scroll_root(&search.scroll, window, cx);
        v_flex()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &OpenSearch, _, cx| this.close_search(cx)))
            .on_key_down(cx.listener(Self::search_key))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                h_flex()
                    .flex_none()
                    .h(HEAD)
                    .gap(theme.space(2.5))
                    .px(theme.space(4.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(icon(Icon::Search, theme.muted_foreground))
                    .child(div().flex_1().min_w_0().child(search.query.clone())),
            )
            .child(self.search_results(theme, search, &sections, highlighted.as_ref(), window, cx))
            .child(
                div()
                    .flex_none()
                    .px(theme.space(3.0))
                    .py(theme.space(2.5))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(search_kinds(theme, search, &sections, cx)),
            )
            .into_any_element()
    }

    fn search_results(
        &self,
        theme: &Theme,
        search: &Search,
        sections: &[Section],
        highlighted: Option<&Choice>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = search.query.focus_handle(cx);
        let mut rows = Vec::new();
        for section in sections.iter().filter(|section| search.shows(section)) {
            let (label, ink) = if section.urgent {
                ("Needs you", theme.warning)
            } else {
                (section.kind.label(), theme.muted_foreground)
            };
            rows.push(
                div()
                    .flex_none()
                    .px(theme.space(2.0))
                    .pt(theme.space(2.0))
                    .pb(theme.space(1.0))
                    .text_caption(theme.typography)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(label)
                    .into_any_element(),
            );
            for found in &section.found {
                let lit = highlighted == Some(&found.choice);
                let row = found_row(theme, rows.len(), found, lit, cx)
                    .when(lit, |row| row.aria_active_descendant_of(&field, window));
                rows.push(row.into_any_element());
            }
        }
        if rows.is_empty() {
            let nothing = match search.only {
                None => "Nothing matches.",
                Some(kind) => kind.nothing(tally(sections, Some(kind)).total),
            };
            rows.push(
                div()
                    .px(theme.space(2.0))
                    .py(theme.space(1.5))
                    .text_size(small(theme))
                    .text_color(theme.muted_foreground)
                    .child(nothing)
                    .into_any_element(),
            );
        }
        div()
            .relative()
            .flex_none()
            .h(RESULTS.min(window.viewport_size().height / 2.0))
            .child(
                div()
                    .id("search-results")
                    .role(Role::ListBox)
                    .aria_label("Results")
                    .flex()
                    .flex_col()
                    .size_full()
                    .px(theme.space(2.0))
                    .pt(theme.space(1.0))
                    .pb(theme.space(2.0))
                    .overflow_y_scroll()
                    .track_scroll(&search.scroll)
                    .children(rows),
            )
            .child(Scrollbar::new("search-scrollbar", search.scroll.clone()))
            .into_any_element()
    }
}

struct Tally {
    total: usize,
    found: usize,
}

fn tally(sections: &[Section], kind: Option<Kind>) -> Tally {
    let counted = sections
        .iter()
        .filter(|section| kind.is_none_or(|kind| kind == section.kind));
    counted.fold(Tally { total: 0, found: 0 }, |sum, section| Tally {
        total: sum.total + section.total,
        found: sum.found + section.found.len(),
    })
}

fn search_kinds(
    theme: &Theme,
    search: &Search,
    sections: &[Section],
    cx: &Context<Manager>,
) -> ToggleGroup {
    let kinds = [None].into_iter().chain(Kind::ALL.map(Some));
    let selected = kinds
        .clone()
        .position(|kind| kind == search.only)
        .unwrap_or(0);
    let digit = theme.typography.secondary * 0.62;
    let pills = kinds.map(|kind| {
        let Tally { total, found } = tally(sections, kind);
        let label = kind.map_or("All", Kind::label);
        ToggleItem::new(label).end_slot(
            div()
                .debug_selector(move || format!("search-{label}"))
                .min_w(digit * total.to_string().len() as f32)
                .opacity(0.7)
                .font_features(tabular())
                .child(found.to_string()),
        )
    });
    let this = cx.weak_entity();
    ToggleGroup::new("search-kinds", "Show", pills, selected)
        .pills()
        .on_select(move |index, window, cx| {
            this.update(cx, |this, cx| {
                let Some(search) = &mut this.search else {
                    return;
                };
                search.only = index.checked_sub(1).map(|index| Kind::ALL[index]);
                search.restart();
                if !nav::keyboard_input(window, cx) {
                    window.focus(&search.query.focus_handle(cx), cx);
                }
                cx.notify();
            })
            .ok();
        })
}

fn found_row(
    theme: &Theme,
    index: usize,
    found: &Found,
    lit: bool,
    cx: &Context<Manager>,
) -> Stateful<Div> {
    let about = match &found.status {
        Some(glance) => Some(glance.sentence()),
        None => found.note.clone(),
    };
    let status = found
        .status
        .as_ref()
        .map(|glance| state(theme, glance.standing).flex_none().ml_auto());
    let choice = found.choice.clone();
    let name = found.name.clone();
    h_flex()
        .id(("search-result", index))
        .debug_selector(move || format!("search-{name}"))
        .role(Role::ListBoxOption)
        .aria_label(found.name.clone())
        .when_some(about, |row, about| row.aria_description(about))
        .aria_selected(lit)
        .flex_none()
        .h(ROW)
        .px(theme.space(2.0))
        .gap(theme.space(2.0))
        .rounded(theme.radius.small)
        .when(lit, |row| row.bg(theme.accent))
        .pointer_cursor(theme)
        .when(!lit, |row| {
            row.hover(|row| row.bg(theme.accent.opacity(0.5)))
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.choose(choice.clone(), window, cx)
        }))
        .child(div().min_w_0().truncate().child(found.name.clone()))
        .children(found.note.clone().map(|note| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_caption(theme.typography)
                .text_color(theme.muted_foreground)
                .child(note)
        }))
        .children(status)
}
