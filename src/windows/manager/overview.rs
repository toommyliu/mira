use std::{collections::HashSet, rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    PointerCursor as _, Theme,
    components::Empty,
    h_flex, nav,
    primitives::{
        Align, Button, ContextMenu, DropdownMenu, Icon, MenuItem, Scrollbar,
        button::{Size, Variant},
        icon, small_icon,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Ask, Manager, PickServer, Scope,
    account::Action,
    blocker::{Blocker, Quick},
    drag::{Over, Rows},
    run::RunRequest,
    shared, tab_of,
    view::{Items, back_link, list_fade, server_items, targets_item, title},
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    fleet::{
        servers::ServerDirectory,
        view::{FleetSnapshot, SetupView},
    },
    settings,
    tabs::{
        dialogs::DialogReply,
        presence::{Presence, Standing},
        setup::{Conflicts, stoppable},
    },
    windows::{
        client::drag_area,
        glance::{Glance, Ink, dot},
        redacted,
    },
};

const ROW_MIN: Pixels = px(280.0);
const ROW_HEIGHT: Pixels = px(44.0);
const ROW_LINE: Pixels = px(18.0);
const TITLE_MIN: Pixels = px(200.0);
const BAR_ROOM: Pixels = px(64.0);
const NARROW_BAR: Pixels = px(640.0);
const MENU_WIDTH: Pixels = px(200.0);
const SERVER_MENU_WIDTH: Pixels = px(280.0);

const COUNTED: [Standing; 6] = [
    Standing::NeedsYou,
    Standing::Starting,
    Standing::Running,
    Standing::Idle,
    Standing::Done,
    Standing::Offline,
];

fn counted(standing: Standing, count: usize) -> String {
    match standing {
        Standing::NeedsYou => need_you(count),
        _ => format!("{count} {}", standing.label().to_lowercase()),
    }
}

pub(super) fn need_you(count: usize) -> String {
    match count {
        1 => "1 needs you".to_owned(),
        count => format!("{count} need you"),
    }
}

pub(super) fn can_launch(presence: Option<&Presence>) -> bool {
    presence.is_none_or(|presence| matches!(presence, Presence::Closed(_) | Presence::Unopened(_)))
}

fn columns(pane: Pixels, theme: &Theme) -> usize {
    let gap = theme.space(8.0);
    let inner = pane - theme.space(4.0) * 2.0;
    ((inner + gap) / (ROW_MIN + gap)).floor().clamp(1.0, 6.0) as usize
}

pub(super) struct Row {
    pub(super) account: Account,
    glance: Glance,
    blocker: Option<Blocker>,
}

impl Manager {
    pub(super) fn rows(&self, fleet: &FleetSnapshot, now: Instant, cx: &App) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .scope_accounts(cx)
            .into_iter()
            .map(|account| {
                let id = account.id();
                let presence = fleet.presence(&id).unwrap_or(&Presence::Closed(None));
                let tab = presence
                    .standing()
                    .needs_you()
                    .then(|| tab_of(fleet, &id))
                    .flatten();
                let question = tab
                    .and_then(|tab| tab.active_dialog.as_ref())
                    .map(|dialog| dialog.request.message());
                Row {
                    glance: Glance::of(presence, question, now),
                    blocker: Blocker::of(presence, tab),
                    account,
                }
            })
            .collect();
        rows.sort_by_key(|row| !row.glance.standing.needs_you());
        rows
    }

    pub(super) fn shows(&self, row: &Row) -> bool {
        self.filter
            .is_none_or(|filter| row.glance.standing == filter)
    }

    pub(super) fn overview(
        &mut self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = window.viewport_size().width - self.sidebar_width(theme, cx);
        self.columns = columns(pane, theme);
        nav::set_scroll_root(&self.grid_scroll, window, cx);
        let rows = self.rows(fleet, Instant::now(), cx);
        if self
            .filter
            .is_some_and(|filter| !rows.iter().any(|row| row.glance.standing == filter))
        {
            self.filter = None;
        }
        let setup = match self.page.scope() {
            Scope::All => None,
            Scope::Setup(id) => fleet.setup(id),
        };
        let header = self.overview_header(theme, setup, &rows, fleet, window, cx);
        let schedulable =
            setup.filter(|view| view.planned.is_some() || start_blocked(view).is_none());
        let schedule = schedulable.map(|view| {
            h_flex()
                .flex_none()
                .px(theme.space(4.0))
                .pt(theme.space(1.0))
                .pb(theme.space(2.0))
                .child(self.schedule_control(theme, view, window, cx))
        });
        let empty = rows.is_empty();
        let shown: Vec<Row> = rows.into_iter().filter(|row| self.shows(row)).collect();
        if self.filter.is_some() && !self.checked.is_empty() {
            let shown: HashSet<AccountId> = shown.iter().map(|row| row.account.id()).collect();
            self.checked.retain(|id| shown.contains(id));
        }
        let selected = self.checked_accounts(cx);
        let bar_shown = !selected.is_empty();
        let dragged = self.dragging_grid().then(|| {
            let rows = Rows {
                scroll: self.grid_scroll.clone(),
                ids: shown.iter().map(|row| row.account.id()).collect(),
                first: 0,
            };
            self.drag_layer(rows, cx)
        });
        let centered: Vec<bool> = shown
            .chunks(self.columns)
            .flat_map(|line| {
                let one_line = !line.iter().any(|row| row.glance.has_line());
                std::iter::repeat_n(one_line, line.len())
            })
            .collect();
        let shown: Vec<AnyElement> = shown
            .into_iter()
            .zip(centered)
            .map(|(row, centered)| self.account_row(theme, row, centered, window, cx))
            .collect();
        let list = if let Some(view) = setup.filter(|_| empty) {
            empty_setup(theme, view, cx).into_any_element()
        } else {
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("accounts-grid")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.grid_scroll)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                let add = event.modifiers.platform || event.modifiers.shift;
                                let scroll = this.grid_scroll.clone();
                                this.press(Over::Grid { add }, &scroll, event, cx);
                            }),
                        )
                        .grid()
                        .grid_cols(self.columns as u16)
                        .content_start()
                        .gap_x(theme.space(8.0))
                        .px(theme.space(4.0))
                        .pt(theme.space(1.0))
                        .pb(if bar_shown {
                            BAR_ROOM
                        } else {
                            theme.space(6.0)
                        })
                        .children(shown),
                )
                .child(list_fade(
                    theme.background,
                    (-self.grid_scroll.offset().y).min(theme.space(2.0)),
                ))
                .children(dragged)
                .child(Scrollbar::new(
                    "accounts-scrollbar",
                    self.grid_scroll.clone(),
                ))
                .into_any_element()
        };
        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .children(self.notices(theme, cx))
            .children(schedule)
            .child(list)
            .when(bar_shown, |content| {
                content.child(self.selection_bar(theme, selected, fleet, window, cx))
            })
            .into_any_element()
    }

    fn overview_header(
        &self,
        theme: &Theme,
        setup: Option<&SetupView>,
        rows: &[Row],
        fleet: &FleetSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = self.status_line(theme, rows, window, cx);
        let actions = h_flex()
            .flex_none()
            .occlude()
            .gap(theme.space(1.5))
            .debug_selector(|| "overview-actions".into())
            .map(|actions| match setup {
                Some(view) => actions.children(self.setup_actions(theme, view, cx)),
                None => actions.children(self.fleet_actions(rows, fleet, cx)),
            });
        let about = v_flex()
            .flex_1()
            .min_w(TITLE_MIN)
            .debug_selector(|| "overview-title".into())
            .map(|about| match setup {
                Some(view) => about
                    .gap(px(2.0))
                    .child(title(theme, view.setup.name.clone()))
                    .children(view.summary.clone().map(|scripts| {
                        div()
                            .text_size(small(theme))
                            .text_color(theme.muted_foreground)
                            .child(scripts)
                    }))
                    .child(status),
                None => about
                    .min_h(theme.layout.control)
                    .justify_center()
                    .child(status),
            });
        let line = (!settings::manager_sidebar(cx)).then(|| {
            let here = match setup {
                Some(_) => {
                    let all = cx.listener(|this, _, _, cx| this.open_scope(Scope::All, cx));
                    back_link(theme, "Overview".into(), all)
                }
                None => title(theme, "Overview"),
            };
            self.search_line(theme, here, window, cx)
        });
        v_flex().flex_none().children(line).child(
            self.pane_top(theme, cx).child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_start()
                    .gap_x(theme.space(3.0))
                    .gap_y(theme.space(2.0))
                    .child(about)
                    .child(actions),
            ),
        )
    }

    fn status_line(
        &self,
        theme: &Theme,
        rows: &[Row],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let parts: Vec<(Standing, usize)> = COUNTED
            .into_iter()
            .map(|standing| {
                let of = |row: &&Row| row.glance.standing == standing;
                (standing, rows.iter().filter(of).count())
            })
            .filter(|(_, count)| *count > 0)
            .collect();
        let last = parts.len().saturating_sub(1);
        let hit = theme.space(1.0);
        h_flex()
            .id("status-filter")
            .role(Role::Group)
            .aria_label("Filter by status")
            .flex_wrap()
            .ml(-hit)
            .text_size(small(theme))
            .line_height(theme.typography.body_line)
            .font_features(tabular())
            .children(
                parts
                    .into_iter()
                    .enumerate()
                    .map(|(index, (standing, count))| {
                        let pressed = self.filter == Some(standing);
                        let ink = match (standing, self.filter) {
                            (Standing::NeedsYou, None) => theme.warning,
                            (Standing::NeedsYou, _) if pressed => theme.warning,
                            (_, None) => theme.muted_foreground,
                            _ if pressed => theme.foreground,
                            _ => theme.faint_foreground(),
                        };
                        let lit = if standing.needs_you() {
                            theme.warning
                        } else {
                            theme.foreground
                        };
                        let label = SharedString::from(counted(standing, count));
                        let focus = nav::focus_handle(("status-focus", index), window, cx);
                        let ring = nav::keyboard_focused(&focus, window, cx);
                        h_flex()
                            .flex_none()
                            .child(
                                div()
                                    .id(("status-part", index))
                                    .debug_selector(move || format!("filter-{standing:?}"))
                                    .role(Role::Button)
                                    .aria_label(label.clone())
                                    .aria_toggled(if pressed {
                                        Toggled::True
                                    } else {
                                        Toggled::False
                                    })
                                    .track_focus(&focus.tab_stop(true))
                                    .relative()
                                    .occlude()
                                    .px(hit)
                                    .rounded(theme.radius.tag)
                                    .pointer_cursor(theme)
                                    .text_color(ink)
                                    .when(pressed, |part| part.underline())
                                    .hover(move |part| part.text_color(lit).underline())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.set_filter((!pressed).then_some(standing), cx)
                                    }))
                                    .child(label)
                                    .when(ring, |part| {
                                        part.child(theme.ring_around(
                                            theme.ring,
                                            theme.radius.tag,
                                            px(0.0),
                                        ))
                                    }),
                            )
                            .when(index < last, |part| {
                                part.child(div().text_color(theme.muted_foreground).child("·"))
                            })
                    }),
            )
            .map(|line| div().child(line))
    }

    fn fleet_actions(
        &self,
        rows: &[Row],
        fleet: &FleetSnapshot,
        cx: &mut Context<Self>,
    ) -> Vec<Button> {
        let accounts = |keep: &dyn Fn(&Account) -> bool| -> Vec<Account> {
            rows.iter()
                .filter(|row| self.shows(row) && keep(&row.account))
                .map(|row| row.account.clone())
                .collect()
        };
        let closed = accounts(&|account| can_launch(fleet.presence(&account.id())));
        let working = accounts(&|account| {
            fleet
                .presence(&account.id())
                .is_some_and(|presence| busy(&account.id(), presence, cx))
        });
        let launch = (!closed.is_empty()).then(|| {
            Button::new("launch-all", "Launch all")
                .on_click(cx.listener(move |this, _, _, cx| this.launch(closed.clone(), cx)))
        });
        let stop = (!working.is_empty()).then(|| {
            Button::new("stop-all", "Stop all")
                .on_click(cx.listener(move |this, _, _, cx| this.stop(working.clone(), cx)))
        });
        let run = Button::new("run", "Run script…")
            .variant(Variant::Primary)
            .on_click(
                cx.listener(|this, _, window, cx| this.open_run(RunRequest::All, window, cx)),
            );
        launch.into_iter().chain(stop).chain([run]).collect()
    }

    fn setup_actions(
        &self,
        theme: &Theme,
        view: &SetupView,
        cx: &mut Context<Self>,
    ) -> Vec<Button> {
        let id = view.setup.id();
        let missing = start_blocked(view);
        let stop = (view.running + view.waiting > 0).then(|| {
            Button::new("stop-setup", "Stop")
                .on_click(cx.listener(|this, _, _, cx| this.stop_setup(cx)))
        });
        let this = cx.weak_entity();
        let start = |key: &'static str, label: &'static str, conflicts: Conflicts| {
            let this = this.clone();
            Button::new(key, label)
                .disabled(missing.is_some())
                .when_some(missing, Button::tooltip)
                .on_click(move |event, _, cx| {
                    if event.click_count() == 1 {
                        let conflicts = conflicts.clone();
                        let _ = this.update(cx, |this, cx| this.start_setup(id, conflicts, cx));
                    }
                })
        };
        [
            Some(
                Button::new("edit-setup", "Edit")
                    .variant(Variant::Ghost)
                    .text_color(theme.muted_foreground)
                    .start_slot(icon(Icon::SquarePen, theme.muted_foreground))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_setup(id, window, cx)),
                    ),
            ),
            stop,
            Some(start("queue-setup", "Add to queue", Conflicts::Enqueue)),
            Some(
                start("start-setup", "Start", Conflicts::Ask)
                    .variant(Variant::Primary)
                    .when(missing.is_none(), |start| start.shortcut("⌘⏎")),
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn account_row(
        &self,
        theme: &Theme,
        row: Row,
        centered: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Row {
            account,
            glance,
            blocker,
        } = row;
        let id = account.id();
        let username = account.username.clone();
        let name = redacted::account(&account, cx);
        let ink = Ink::of(theme, glance.standing, false);
        let checked = self.checked.contains(&id);
        let focused = self.cursor.as_ref() == Some(&id)
            && self.focus.is_focused(window)
            && nav::keyboard_input(window, cx);
        let bleed = theme.space(2.0);
        let has_line = glance.has_line();
        let fixes = blocker
            .filter(|_| self.filter == Some(Standing::NeedsYou))
            .map(|blocker| {
                h_flex()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex_wrap()
                    .gap(theme.space(1.5))
                    .pb(theme.space(2.5))
                    .children(self.quick_fix(&account, &blocker, cx))
            });
        let items = account_menu(cx.weak_entity(), account.clone());
        let selector = username.clone();
        let line = div()
            .id(SharedString::from(format!("account-{username}")))
            .debug_selector(move || format!("account-{selector}"))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_description(glance.sentence())
            .aria_selected(checked)
            .relative()
            .mx(-bleed)
            .my(theme.space(1.0))
            .px(bleed)
            .py(theme.space(1.0))
            .min_h(ROW_HEIGHT)
            .when(centered, |line| line.flex().flex_col().justify_center())
            .rounded(theme.radius.small)
            .pointer_cursor(theme)
            .map(|line| {
                if checked {
                    line.bg(theme.accent)
                } else {
                    line.hover(|line| line.bg(theme.ghost_hover()))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                let modifiers = event.modifiers();
                if modifiers.platform {
                    this.toggle(id.clone(), cx);
                } else if modifiers.shift {
                    this.select_through(id.clone(), cx);
                } else {
                    this.open_page(id.clone(), cx);
                }
            }))
            .child(
                h_flex()
                    .min_w_0()
                    .h(ROW_LINE)
                    .gap(theme.space(2.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(ROW_LINE)
                            .text_color(ink.name)
                            .child(name),
                    )
                    .when(ink.dot.is_some(), |line| line.child(dot(ink.dot)))
                    .child(glance.status(theme, &ink)),
            )
            .when(has_line, |line| {
                line.child(if fixes.is_some() {
                    glance.paragraph(theme, &ink)
                } else {
                    glance.line(theme, &ink)
                })
            })
            .when(focused, |line| {
                line.child(theme.ring_around(theme.ring, theme.radius.small, px(0.0)))
            });
        ContextMenu::new(
            SharedString::from(format!("account-menu-{username}")),
            "Account actions",
        )
        .items(move |window, cx| items(window, cx))
        .child(
            v_flex()
                .min_w_0()
                .border_b_1()
                .border_color(theme.border)
                .child(line)
                .children(fixes),
        )
        .into_any_element()
    }

    pub(super) fn quick_fix(
        &self,
        account: &Account,
        blocker: &Blocker,
        cx: &mut Context<Self>,
    ) -> Vec<Button> {
        let button = |at: usize, label: SharedString| {
            let id = SharedString::from(format!("fix-{at}-{}", account.username));
            Button::new(id, label)
        };
        let dialog = blocker.dialog();
        let reply = |at: usize,
                     label: SharedString,
                     answer: fn(usize) -> DialogReply,
                     cx: &mut Context<Self>| {
            button(at, label).on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 1
                    && let Some((tab, reply)) = dialog
                {
                    this.reply(tab, reply, answer(at), cx);
                }
            }))
        };
        let accept = |_| DialogReply::Accept { text: None };
        let act = |at: usize,
                   label: &'static str,
                   act: fn(&mut Manager, Account, &mut Context<Manager>),
                   cx: &mut Context<Self>| {
            let account = account.clone();
            button(at, label.into()).on_click(cx.listener(
                move |this, event: &ClickEvent, _, cx| {
                    if event.click_count() == 1 {
                        act(this, account.clone(), cx)
                    }
                },
            ))
        };
        match blocker.quick() {
            Quick::Continue => vec![reply(0, "Continue".into(), accept, cx)],
            Quick::Confirm {
                cancel,
                accept: label,
            } => vec![
                reply(0, cancel, |_| DialogReply::Cancel, cx),
                reply(1, label, accept, cx),
            ],
            Quick::Pick(choices) => choices
                .into_iter()
                .enumerate()
                .map(|(at, choice)| reply(at, choice, DialogReply::Pick, cx))
                .collect(),
            Quick::Open(label) => vec![act(
                0,
                label,
                |this, account, cx| this.open_page(account.id(), cx),
                cx,
            )],
            Quick::LogIn { edit } => {
                let mut fixes = vec![act(
                    0,
                    "Log in",
                    |this, account, cx| this.launch(vec![account], cx),
                    cx,
                )];
                if edit {
                    fixes.push(act(
                        1,
                        "Edit account",
                        |this, account, cx| this.edit(Some(&account), cx),
                        cx,
                    ));
                }
                fixes
            }
            Quick::Launch => vec![act(
                0,
                "Launch",
                |this, account, cx| this.launch(vec![account], cx),
                cx,
            )],
            Quick::Close => vec![act(
                0,
                "Close tab",
                |this, account, cx| this.close(vec![account], cx),
                cx,
            )],
            Quick::Restart => vec![act(
                0,
                "Restart",
                |this, account, cx| this.restart(&account, cx),
                cx,
            )],
            Quick::RunAgain(script) => {
                let account = account.clone();
                vec![button(0, "Run again".into()).on_click(cx.listener(
                    move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 1 {
                            this.run(vec![account.clone()], script.clone(), cx)
                        }
                    },
                ))]
            }
        }
    }

    fn selection_bar(
        &self,
        theme: &Theme,
        selected: Vec<Account>,
        fleet: &FleetSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let narrow = window.viewport_size().width - self.sidebar_width(theme, cx) < NARROW_BAR;
        let separator = || {
            div()
                .flex_none()
                .mx(layout.space(1.0))
                .w(px(1.0))
                .h(px(16.0))
                .bg(theme.border)
        };
        let presence = |account: &Account| fleet.presence(&account.id());
        let bulk = |id: &'static str,
                    label: &'static str,
                    targets: Vec<Account>,
                    run: fn(&mut Manager, Vec<Account>, &mut Context<Manager>),
                    cx: &mut Context<Self>| {
            Button::new(id, label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .on_click(cx.listener(move |this, _, _, cx| run(this, targets.clone(), cx)))
        };
        let menu_button = |id: &'static str, label: &'static str| {
            Button::new(id, label)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground))
        };
        let runnable = selected
            .iter()
            .any(|account| !presence(account).is_some_and(Presence::broken));
        let ids: Vec<AccountId> = selected.iter().map(Account::id).collect();
        let run = runnable.then(|| {
            Button::new("run-selected", "Run script…")
                .variant(Variant::Ghost)
                .size(Size::Small)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_run(RunRequest::Accounts(ids.clone()), window, cx)
                }))
        });
        let (open, closed): (Vec<Account>, Vec<Account>) = selected
            .iter()
            .cloned()
            .partition(|account| presence(account).is_some_and(Presence::opened));
        let stoppable_any = !stoppable(
            selected
                .iter()
                .filter_map(|account| Some((account.id(), presence(account)?))),
            cx,
        )
        .is_empty();
        let ids: HashSet<AccountId> = selected.iter().map(Account::id).collect();
        let current = shared(&selected, |account| &account.server);
        let servers = ServerDirectory::servers(cx).to_vec();
        let this = cx.weak_entity();
        let server_items: Items = Rc::new(move |_, cx| {
            let this = this.clone();
            let ids = ids.clone();
            let pick: PickServer = Rc::new(move |server, _, cx| {
                this.update(cx, |manager, cx| {
                    manager.set_servers(ids.clone(), server, cx)
                })
                .ok();
            });
            server_items(&servers, current.as_ref().map(Option::as_deref), &pick, cx)
        });
        let add_items: Option<Items> = (self.page.scope() == Scope::All).then(|| {
            let setups: Vec<(SetupId, SharedString)> = AccountsStore::read(cx)
                .setups()
                .iter()
                .map(|setup| {
                    let name = redacted::setup(setup.id(), setup.name.clone(), cx);
                    (setup.id(), name)
                })
                .collect();
            let this = cx.weak_entity();
            let targets = selected.clone();
            Rc::new(move |_: &mut Window, _: &mut App| {
                let mut items: Vec<MenuItem> = setups
                    .iter()
                    .map(|(id, name)| {
                        let id = *id;
                        targets_item(
                            &this,
                            &targets,
                            name.clone(),
                            move |manager, targets, _, cx| manager.add_to_setup(id, targets, cx),
                        )
                    })
                    .collect();
                if !items.is_empty() {
                    items.push(MenuItem::separator());
                }
                items.push(targets_item(
                    &this,
                    &targets,
                    "New setup",
                    |manager, targets, window, cx| manager.new_setup_from(targets, window, cx),
                ));
                items
            }) as Items
        });
        let settings: Vec<AnyElement> = if narrow {
            let add = add_items.clone();
            vec![
                DropdownMenu::new("selected-more")
                    .width(MENU_WIDTH)
                    .align(Align::End)
                    .trigger(menu_button("selected-more-trigger", "More"))
                    .items(move |window, cx| {
                        let mut items =
                            vec![MenuItem::submenu("Login server", server_items(window, cx))];
                        if let Some(add) = &add {
                            items.push(MenuItem::submenu("Add to setup", add(window, cx)));
                        }
                        items
                    })
                    .into_any_element(),
            ]
        } else {
            let mut menus = vec![
                DropdownMenu::new("selected-server")
                    .width(SERVER_MENU_WIDTH)
                    .max_height(px(360.0))
                    .trigger(menu_button("selected-server-trigger", "Login server"))
                    .items(move |window, cx| server_items(window, cx))
                    .into_any_element(),
            ];
            if let Some(add) = add_items {
                menus.push(
                    DropdownMenu::new("add-to-setup")
                        .width(MENU_WIDTH)
                        .max_height(px(320.0))
                        .trigger(menu_button("add-to-setup-trigger", "Add to setup"))
                        .items(move |window, cx| add(window, cx))
                        .into_any_element(),
                );
            }
            menus
        };
        h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .justify_center()
            .px(layout.space(3.0))
            .pt(layout.space(6.0))
            .pb(layout.space(3.0))
            .bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(theme.background.opacity(0.0), 0.0),
                gpui::linear_color_stop(theme.background, 0.45),
            ))
            .child(
                theme
                    .floating_bar()
                    .id("selection-bar")
                    .debug_selector(|| "selection-bar".into())
                    .occlude()
                    .role(Role::Toolbar)
                    .aria_label("Selected accounts")
                    .max_w_full()
                    .child(
                        div()
                            .pr(px(2.0))
                            .font_weight(FontWeight::MEDIUM)
                            .font_features(tabular())
                            .whitespace_nowrap()
                            .child(format!("{} selected", selected.len())),
                    )
                    .child(
                        Button::icon("clear-selection", Icon::X, "Clear selection")
                            .size(Size::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.clear_selection(cx))),
                    )
                    .child(separator())
                    .when(!closed.is_empty(), |bar| {
                        bar.child(bulk(
                            "launch-selected",
                            "Launch",
                            closed,
                            Manager::launch,
                            cx,
                        ))
                    })
                    .children(run)
                    .when(stoppable_any, |bar| {
                        bar.child(bulk("stop-selected", "Stop", selected, Manager::stop, cx))
                    })
                    .when(!open.is_empty(), |bar| {
                        let label = if open.len() == 1 {
                            "Close tab"
                        } else {
                            "Close tabs"
                        };
                        bar.child(bulk("close-selected", label, open, Manager::close, cx))
                    })
                    .child(separator())
                    .children(settings),
            )
    }

    pub(super) fn no_accounts(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let top = if settings::manager_sidebar(cx) {
            drag_area().flex_none().h(theme.layout.chrome)
        } else {
            self.search_line(theme, title(theme, "Overview"), window, cx)
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .child(top)
            .children(self.notices(theme, cx))
            .child(
                div().flex().flex_1().items_center().justify_center().child(
                    Empty::new("No accounts yet", "Add an account to launch it from here.").action(
                        Button::new("add-first-account", "Add account")
                            .variant(Variant::Primary)
                            .shortcut("⇧⌘N")
                            .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                    ),
                ),
            )
            .child(drag_area().h(theme.space(4.0)))
            .into_any_element()
    }
}

fn start_blocked(view: &SetupView) -> Option<&'static str> {
    if view.setup.queue.is_empty() {
        Some("Add a script to this setup first")
    } else if view.members.is_empty() {
        Some("Add at least one account to this setup first")
    } else {
        None
    }
}

fn empty_setup(theme: &Theme, view: &SetupView, cx: &mut Context<Manager>) -> Div {
    let (says, add) = if view.setup.queue.is_empty() {
        (
            "This setup has no scripts or accounts.",
            "Add scripts and accounts",
        )
    } else {
        ("This setup has no accounts.", "Add accounts")
    };
    let id = view.setup.id();
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(theme.space(3.0))
        .py(theme.space(6.0))
        .text_color(theme.muted_foreground)
        .child(says)
        .child(
            Button::new("fill-setup", add)
                .variant(Variant::Primary)
                .on_click(cx.listener(move |this, _, window, cx| this.edit_setup(id, window, cx))),
        )
}

pub(super) fn small(theme: &Theme) -> Pixels {
    theme.typography.body - px(1.0)
}

fn busy(id: &AccountId, presence: &Presence, cx: &App) -> bool {
    !stoppable([(id.clone(), presence)], cx).is_empty()
}

fn account_menu(this: WeakEntity<Manager>, account: Account) -> Items {
    Rc::new(move |_, cx| {
        let Some(manager) = this.upgrade() else {
            return Vec::new();
        };
        let id = account.id();
        let manager = manager.read(cx);
        let fleet = manager.fleet.read(cx).snapshot().clone();
        let checked = manager.checked.contains(&id);
        let mut items: Vec<MenuItem> = Action::in_menu(&id, &fleet, cx)
            .into_iter()
            .map(|action| {
                let account = account.clone();
                targets_item(&this, &[], action.label(), move |manager, _, window, cx| {
                    action.run(manager, account.clone(), window, cx)
                })
            })
            .collect();
        let select = if checked { "Deselect" } else { "Select" };
        items.extend([
            MenuItem::separator(),
            targets_item(&this, &[], select, move |manager, _, _, cx| {
                manager.toggle(id.clone(), cx)
            }),
            edit_item(&this, &account),
            remove_item(&this, &account, cx),
        ]);
        items
    })
}

pub(super) fn edit_item(this: &WeakEntity<Manager>, account: &Account) -> MenuItem {
    let edited = account.clone();
    targets_item(this, &[], "Edit account", move |manager, _, _, cx| {
        manager.edit(Some(&edited), cx)
    })
}

pub(super) fn remove_item(this: &WeakEntity<Manager>, account: &Account, cx: &App) -> MenuItem {
    let ask = Ask::Remove {
        account: account.clone(),
    };
    let remove = targets_item(this, &[], "Remove account…", move |manager, _, _, cx| {
        manager.ask(ask.clone(), cx)
    })
    .danger();
    match super::busy(&account.id(), "removing it", cx) {
        Some(blocked) => remove.disabled(true).description(blocked),
        None => remove,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_count_agrees_with_its_number() {
        assert_eq!(counted(Standing::NeedsYou, 1), "1 needs you");
        assert_eq!(counted(Standing::NeedsYou, 8), "8 need you");
        assert_eq!(counted(Standing::Starting, 1), "1 starting");
        assert_eq!(counted(Standing::Offline, 3), "3 offline");
    }
}
