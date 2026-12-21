use std::{cell::LazyCell, rc::Rc, sync::Arc, time::Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    KeyDownEvent, KeyUpEvent, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, PointerCursor as _, StyledExt as _, Theme, Tone,
    components::Empty,
    h_flex,
    primitives::{
        Alert, Align, Button, ContextMenu, Dialog, DropdownMenu, Field, HoverCard, Icon, MenuItem,
        Placement, Scrollbar, SegmentedProgress, Side, Signal, Tab, Tabs,
        button::{Joined, Size, Variant},
        small_icon, text_field,
    },
    theme::tabular,
    v_flex,
};

use super::{
    AddAccount, Ask, Confirming, Dismiss, Form, Manager, NewSetup, Page, PickServer, Problem,
    Scope, ServerCheckStatus, ServerDirectory, StartSetup,
    blocker::Blocker,
    join_names, plural,
    schedule::{card_rows, next_run},
    server_note, tab_of,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    fleet::view::{FleetSnapshot, SetupScript, SetupView},
    ruffle::net,
    schedules, script_inputs,
    tabs::{
        presence::{MemberStatus, Presence},
        script_catalog,
        setup::{Conflicts, StartMode},
    },
    windows::{
        account_card::{CardAction, CardJob, CardLine, Mood, ago, card, glance},
        client::{CloseSession, bar_title, drag_area, window_bar},
        clock::Hours,
        tab_row::{TabFace, shown_rows},
    },
};

const NO_SERVER: &str = "Choose a server";
const START_KEYS: &str = "⌘⏎";
const START_MENU_WIDTH: gpui::Pixels = px(224.0);
const BAR_ROOM: gpui::Pixels = px(64.0);

fn mood_color(theme: &Theme, mood: Mood) -> gpui::Hsla {
    match mood {
        Mood::Quiet => theme.muted_foreground,
        Mood::Plain => theme.foreground,
        Mood::Warning => theme.warning,
        Mood::Danger => theme.destructive,
    }
}

fn status_color(theme: &Theme, status: MemberStatus) -> gpui::Hsla {
    match status {
        MemberStatus::Failed => theme.destructive,
        MemberStatus::NeedsYou => theme.warning,
        _ => theme.muted_foreground,
    }
}

fn card_height(theme: &Theme) -> gpui::Pixels {
    let typography = theme.typography;
    theme.space(3.0) * 2.0
        + px(2.0)
        + theme.space(1.0)
        + typography.body_line
        + (typography.secondary_line + px(2.0)) * 3.0
}

pub(super) fn server_items(
    servers: &[net::Server],
    current: Option<Option<&str>>,
    theme: &Theme,
    pick: &PickServer,
) -> Vec<MenuItem> {
    let item = |server: String| {
        let pick = pick.clone();
        let checked = current == Some(Some(server.as_str()));
        MenuItem::action(server.clone(), move |window, cx| {
            pick(Some(server.clone()), window, cx)
        })
        .checked(checked)
    };
    let mut items: Vec<MenuItem> = servers
        .iter()
        .map(|server| item(server.name.clone()).end_slot(server_stats(server, theme)))
        .collect();
    if let Some(saved) = current
        .flatten()
        .filter(|saved| !servers.iter().any(|server| server.name == *saved))
    {
        items.push(item(saved.to_owned()));
    }
    if items.is_empty() {
        items.push(MenuItem::action("No servers to show", |_, _| {}).disabled(true));
    }
    items
}

fn server_stats(server: &net::Server, theme: &Theme) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    let (players, color) = if !server.online {
        (SharedString::from("Offline"), theme.muted_foreground)
    } else if server.players >= server.capacity {
        ("Full".into(), theme.foreground)
    } else {
        (server.players.to_string().into(), theme.muted_foreground)
    };
    let ping = server.ping.map(|ping| ping.as_millis());
    h_flex()
        .flex_none()
        .gap(layout.space(3.0))
        .ml(layout.space(4.0))
        .text_size(typography.secondary)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .when(server.members, |stats| stats.child("Members"))
        .child(div().text_color(color).child(players))
        .child(
            div()
                .w(typography.secondary * 3.5)
                .flex()
                .justify_end()
                .whitespace_nowrap()
                .children(ping.map(|ping| format!("{ping} ms"))),
        )
        .child(Signal::new(
            format!("{} connection", server.name),
            match ping {
                _ if !server.online => 0,
                Some(0..100) => 3,
                Some(100..200) => 2,
                Some(_) => 1,
                None => 0,
            },
        ))
}

fn figure(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_weight(FontWeight::NORMAL)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .child(text.into())
}

fn section(theme: &Theme, label: &'static str) -> Div {
    h_flex()
        .flex_none()
        .justify_between()
        .h(px(28.0))
        .pl(theme.space(4.0))
        .pr(theme.space(2.5))
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .child(label)
}

struct StartLabel {
    verb: &'static str,
    name: SharedString,
    again: bool,
    start: StartMode,
    tooltip: Option<String>,
}

impl StartLabel {
    fn full(&self) -> String {
        let Self { verb, name, .. } = self;
        if self.again {
            format!("{verb} {name} again")
        } else {
            format!("{verb} {name}")
        }
    }
}

struct Counts {
    running: usize,
    idle: usize,
    closed: usize,
    done: usize,
}

impl Counts {
    fn of(statuses: impl IntoIterator<Item = MemberStatus>) -> Self {
        let mut counts = Counts {
            running: 0,
            idle: 0,
            closed: 0,
            done: 0,
        };
        for status in statuses {
            match status {
                MemberStatus::Running | MemberStatus::Starting => counts.running += 1,
                MemberStatus::Idle => counts.idle += 1,
                MemberStatus::NotOpen => counts.closed += 1,
                MemberStatus::Done => counts.done += 1,
                MemberStatus::NeedsYou | MemberStatus::Failed => {}
            }
        }
        counts
    }

    fn said(&self, needs: usize) -> String {
        let needs = match needs {
            0 => None,
            1 => Some("1 needs you".to_owned()),
            many => Some(format!("{many} need you")),
        };
        needs
            .into_iter()
            .chain(
                [
                    (self.running, "running"),
                    (self.done, "done"),
                    (self.idle, "idle"),
                    (self.closed, "not open"),
                ]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, word)| format!("{count} {word}")),
            )
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

fn launchable(presence: Option<&Presence>) -> bool {
    presence.is_none_or(|presence| matches!(presence, Presence::Closed(_) | Presence::Unopened(_)))
}

struct Shown {
    account: Account,
    status: MemberStatus,
    blocker: Option<Blocker>,
}

pub(super) struct Grid {
    pub(super) order: Rc<[AccountId]>,
    pub(super) cursor: Option<AccountId>,
}

const TITLE_MIN: gpui::Pixels = px(144.0);

struct SetupRow {
    id: SetupId,
    name: SharedString,
    caption: SharedString,
    members: usize,
    card: Vec<super::schedule::CardRow>,
}

type MenuRun = Rc<dyn Fn(&mut Manager, &mut Context<Manager>)>;

impl Manager {
    fn perform(&mut self, action: CardAction, target: &Account, cx: &mut Context<Self>) {
        match action {
            CardAction::EditLogin => self.edit(Some(target), cx),
            CardAction::Restart => self.restart(target, cx),
            CardAction::LogIn | CardAction::Launch => self.launch(vec![target.clone()], cx),
            CardAction::Show => self.show_account(target.clone(), cx),
            CardAction::Stop => self.stop(vec![target.clone()], cx),
        }
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        window_bar(window, cx)
            .child(bar_title("Manager", cx))
            .child(drag_area().flex_1().h_full())
    }

    fn shown(&self, fleet: &FleetSnapshot, cx: &App) -> Vec<Shown> {
        let setup = match self.page.scope() {
            Scope::All => None,
            Scope::Setup(id) => fleet.setup(id),
        };
        self.scope_accounts(cx)
            .into_iter()
            .map(|account| {
                let id = account.id();
                let member = fleet.accounts.get(&id);
                let presence = member.map(|member| &member.presence);
                let done = setup.is_some_and(|view| view.done.contains(&id));
                let status = presence.map_or(MemberStatus::NotOpen, |presence| {
                    crate::tabs::presence::status(presence, done)
                });
                let blocker =
                    presence.and_then(|presence| Blocker::of(presence, tab_of(fleet, &id)));
                Shown {
                    account,
                    status,
                    blocker,
                }
            })
            .collect()
    }

    fn sidebar(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        hours: &LazyCell<Hours>,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let total = AccountsStore::read(cx).accounts().len();
        let face = theme.clone();
        let overview = Tabs::new("overview", "Overview", 1, move |_| {
            Tab::new("Overview").end_slot(figure(&face, total.to_string()))
        })
        .page_sidebar()
        .small()
        .selected(if self.page == Page::Overview(Scope::All) {
            0
        } else {
            usize::MAX
        })
        .on_select({
            let this = cx.weak_entity();
            move |_, _, cx| {
                this.update(cx, |manager, cx| {
                    manager.set_page(Page::Overview(Scope::All), cx)
                })
                .ok();
            }
        });
        let clock = schedules::now(cx);
        let rows: Rc<[SetupRow]> = fleet
            .setups
            .iter()
            .map(|view| {
                let setup = &view.setup;
                let state = if view.running + view.waiting > 0 {
                    "Running".to_owned()
                } else if !view.members.is_empty() && view.done.len() == view.members.len() {
                    "Done".to_owned()
                } else if view.script.is_none() {
                    "No script".to_owned()
                } else {
                    "Idle".to_owned()
                };
                let next = view
                    .planned
                    .as_ref()
                    .and_then(|planned| next_run(planned, clock, **hours));
                let caption = match next {
                    Some(next) => format!("{state} · {next}"),
                    None => state,
                };
                let card = view
                    .planned
                    .as_ref()
                    .map(|planned| card_rows(planned, clock, **hours))
                    .unwrap_or_default();
                SetupRow {
                    id: setup.id(),
                    name: setup.name.clone().into(),
                    caption: caption.into(),
                    members: view.members.len(),
                    card,
                }
            })
            .collect();
        let selected = match &self.page {
            Page::Overview(Scope::Setup(id)) => rows.iter().position(|row| row.id == *id),
            _ => None,
        };
        let choices = rows.clone();
        let this = cx.weak_entity();
        let row_theme = theme.clone();
        let setups = Tabs::new("setups", "Setups", rows.len(), move |index| {
            let theme = &row_theme;
            let SetupRow {
                id,
                name,
                caption,
                members,
                card,
            } = &rows[index];
            let this = this.clone();
            let id = *id;
            let tab = Tab::new(name.clone())
                .description(caption.clone())
                .child(
                    div()
                        .truncate()
                        .debug_selector(move || format!("setup-{index}"))
                        .child(name.clone()),
                )
                .detail(
                    div()
                        .text_caption(theme.typography)
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(caption.clone()),
                )
                .end_slot(figure(theme, members.to_string()))
                .menu(move |_, _| setup_menu(&this, id));
            if card.is_empty() {
                tab
            } else {
                tab.hover_card(card.iter().fold(
                    HoverCard::new(("setup-card", index), name.clone()),
                    |card, (label, text, tone)| card.row(*label, text.clone(), *tone),
                ))
            }
        })
        .page_sidebar()
        .small()
        .selected(selected.unwrap_or(usize::MAX))
        .on_select({
            let this = cx.weak_entity();
            move |index, _, cx| {
                let id = choices[index].id;
                this.update(cx, |manager, cx| {
                    manager.set_page(Page::Overview(Scope::Setup(id)), cx)
                })
                .ok();
            }
        });
        let accounts = AccountsStore::read(cx).accounts().to_vec();
        let (live, offline): (Vec<Account>, Vec<Account>) = accounts
            .into_iter()
            .partition(|account| matches!(fleet.presence(&account.id()), Some(Presence::Open(_))));
        let glances: Vec<_> = live
            .iter()
            .map(|account| match fleet.presence(&account.id()) {
                Some(Presence::Open(summary)) => glance(summary, now),
                _ => crate::windows::account_card::Glance::quiet("Not open"),
            })
            .collect();
        let rows_shown = shown_rows(fleet.display.tab_rows, fleet.display.tab_height, &glances);
        let faces: Rc<[(AccountId, TabFace)]> = live
            .iter()
            .zip(glances)
            .map(|(account, glance)| {
                (
                    account.id(),
                    TabFace {
                        title: account.name.clone().into(),
                        glance,
                        unseen: false,
                        rows: rows_shown,
                        height: fleet.display.tab_height,
                    },
                )
            })
            .collect();
        let shown_account = self.page.account().cloned();
        let live_selected = shown_account
            .as_ref()
            .and_then(|id| faces.iter().position(|(face, _)| face == id));
        let live_theme = theme.clone();
        let live_faces = faces.clone();
        let live_tabs = Tabs::new(
            "live-accounts",
            "Live accounts",
            faces.len(),
            move |index| {
                let (_, face) = &live_faces[index];
                face.tab(
                    ("live-card", index),
                    &live_theme,
                    Some(index) == live_selected,
                    None,
                )
            },
        )
        .page_sidebar()
        .selected(live_selected.unwrap_or(usize::MAX))
        .on_select({
            let this = cx.weak_entity();
            let faces = faces.clone();
            move |index, _, cx| {
                let id = faces[index].0.clone();
                this.update(cx, |manager, cx| manager.open_page(id, cx))
                    .ok();
            }
        });
        let offline_rows: Rc<[(AccountId, SharedString, SharedString)]> = offline
            .iter()
            .map(|account| {
                let id = account.id();
                let state = match fleet.presence(&id) {
                    Some(Presence::Waiting(_)) => "Queued",
                    Some(Presence::Unopened(_)) => "Couldn't open",
                    _ => "Not open",
                };
                (id, account.name.clone().into(), state.into())
            })
            .collect();
        let offline_selected = shown_account
            .as_ref()
            .and_then(|id| offline_rows.iter().position(|(row, ..)| row == id));
        let offline_theme = theme.clone();
        let offline_list = offline_rows.clone();
        let offline_tabs = Tabs::new(
            "offline-accounts",
            "Offline accounts",
            offline_rows.len(),
            move |index| {
                let (_, name, state) = &offline_list[index];
                let ink = if state.as_ref() == "Couldn't open" {
                    offline_theme.destructive
                } else {
                    offline_theme.muted_foreground
                };
                Tab::new(name.clone())
                    .description(state.clone())
                    .child(
                        div()
                            .truncate()
                            .text_color(offline_theme.muted_foreground)
                            .child(name.clone()),
                    )
                    .end_slot(
                        div()
                            .text_caption(offline_theme.typography)
                            .text_color(ink)
                            .child(state.clone()),
                    )
            },
        )
        .page_sidebar()
        .small()
        .selected(offline_selected.unwrap_or(usize::MAX))
        .on_select({
            let this = cx.weak_entity();
            move |index, _, cx| {
                let id = offline_rows[index].0.clone();
                this.update(cx, |manager, cx| manager.open_page(id, cx))
                    .ok();
            }
        });
        let loaded = AccountsStore::read(cx).open_error().is_none();
        let add = |id: &'static str, label: &'static str, tip: &'static str| {
            Button::icon(id, Icon::Plus, label)
                .size(Size::Small)
                .tooltip(tip)
                .disabled(!loaded)
        };
        theme
            .sidebar_pane()
            .h_full()
            .child(overview)
            .child(
                v_flex()
                    .id("sidebar-lists")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        section(theme, "Setups").child(
                            add("new-setup", "New setup", "New setup (⌘N)")
                                .on_click(cx.listener(|this, _, _, cx| this.new_setup(cx))),
                        ),
                    )
                    .when(!fleet.setups.is_empty(), |list| list.child(setups))
                    .when(fleet.setups.is_empty(), |list| {
                        list.child(
                            div()
                                .px(layout.space(4.0))
                                .pb(layout.space(2.0))
                                .text_caption(typography)
                                .text_color(theme.muted_foreground)
                                .child("Setups run scripts on a group of accounts."),
                        )
                    })
                    .child(
                        section(theme, "Accounts").child(
                            add("new-account", "Add account", "Add account (⌘⇧N)")
                                .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                        ),
                    )
                    .when(!live.is_empty(), |list| list.child(live_tabs))
                    .when(!offline.is_empty(), |list| {
                        list.when(!live.is_empty(), |list| {
                            list.child(
                                div()
                                    .px(layout.space(4.0))
                                    .pt(layout.space(2.0))
                                    .pb(layout.space(0.5))
                                    .text_caption(typography)
                                    .text_color(theme.muted_foreground)
                                    .child("Offline"),
                            )
                        })
                        .child(offline_tabs)
                    }),
            )
            .children(
                crate::windows::updates::button(Placement::new(Side::Right, Align::End), cx).map(
                    |update| {
                        h_flex()
                            .flex_none()
                            .justify_end()
                            .p(layout.space(2.0))
                            .child(update)
                    },
                ),
            )
    }

    fn start_label(&self, view: &SetupView, cx: &App) -> Option<StartLabel> {
        let setup = &view.setup;
        let done = view.done.len();
        let script = setup.script.as_deref()?;
        let name = if setup.members.iter().any(|m| m.assignment.is_some()) {
            "Setup".into()
        } else if let Some(id) = setup.preset {
            script_inputs::inputs(script, cx)
                .and_then(|i| i.preset(id))
                .map_or_else(|| "Missing preset".into(), |p| p.name.clone().into())
        } else {
            script_catalog::name(script, cx)
        };
        Some(match view.primary {
            Some(StartMode::Fresh) => StartLabel {
                verb: "Start",
                again: true,
                start: StartMode::Fresh,
                tooltip: Some(if setup.customized() {
                    "Runs each account’s assignment again".into()
                } else {
                    format!("Runs {name} on every account again")
                }),
                name,
            },
            _ if done > 0 => StartLabel {
                verb: "Continue",
                again: false,
                start: StartMode::Continue,
                tooltip: Some(format!("Skips the {done} already done")),
                name,
            },
            _ => StartLabel {
                verb: "Start",
                again: false,
                start: StartMode::Continue,
                tooltip: None,
                name,
            },
        })
    }

    fn start_controls(
        &self,
        theme: &Theme,
        view: &SetupView,
        when: Option<String>,
        offline: Vec<Account>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let setup = &view.setup;
        let id = setup.id();
        let start_over = view.start_over;
        let no_script = setup.script.is_none();
        let empty = setup.members.is_empty();
        let scheduled = view.planned.is_some();
        let items = move |_: &mut Window, _: &mut App| {
            let mut items = Vec::new();
            if let Some(when) = &when {
                items.push(MenuItem::header(when.clone()));
            }
            if start_over {
                let this = this.clone();
                items.push(MenuItem::action("Start over", move |_, cx| {
                    this.update(cx, |manager, cx| {
                        manager.start_setup(id, StartMode::Fresh, Conflicts::Ask, None, cx)
                    })
                    .ok();
                }));
            }
            if no_script && !empty {
                let this = this.clone();
                items.push(MenuItem::action(
                    "Start with a file…",
                    move |window, cx| {
                        this.update(cx, |manager, cx| manager.choose_start(id, window, cx))
                            .ok();
                    },
                ));
            }
            if !offline.is_empty() {
                let this = this.clone();
                let offline = offline.clone();
                let said = format!(
                    "Launches {} without starting",
                    plural(offline.len(), "account")
                );
                items.push(
                    MenuItem::action("Launch offline", move |_, cx| {
                        this.update(cx, |manager, cx| manager.launch(offline.clone(), cx))
                            .ok();
                    })
                    .description(said),
                );
            }
            if !items.is_empty() {
                items.push(MenuItem::separator());
            }
            let label = if scheduled {
                "Edit schedule…"
            } else {
                "Schedule…"
            };
            let this = this.clone();
            items.push(MenuItem::action(label, move |_, cx| {
                this.update(cx, |manager, cx| manager.edit_schedule(id, cx))
                    .ok();
            }));
            items
        };
        let menu = |label: Option<&'static str>| {
            let trigger = match label {
                Some(label) => Button::new("start-with-trigger", label)
                    .variant(Variant::Primary)
                    .end_slot(small_icon(Icon::ChevronDown, theme.primary_foreground)),
                None => Button::icon(
                    "start-with-trigger",
                    Icon::ChevronDown,
                    "More ways to start",
                )
                .variant(Variant::Primary)
                .joined(Joined::Previous),
            };
            DropdownMenu::new("start-with")
                .width(START_MENU_WIDTH)
                .max_height(px(360.0))
                .align(Align::End)
                .trigger(trigger.disabled(empty && !scheduled))
                .items(items.clone())
        };
        let Some(label) = self.start_label(view, cx) else {
            return menu(Some("Start")).into_any_element();
        };
        let start = label.start;
        h_flex()
            .min_w_0()
            .flex_shrink(1000.0)
            .child(
                Button::new("start-setup", label.full())
                    .variant(Variant::Primary)
                    .joined(Joined::Next)
                    .flex_shrink(1.0)
                    .min_w(px(96.0))
                    .when_some(label.tooltip.as_ref(), |button, tip| {
                        button.tooltip(tip.clone())
                    })
                    .disabled(empty)
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(theme.space(1.0))
                            .child(div().flex_none().child(label.verb))
                            .child(div().min_w_0().truncate().child(label.name.clone()))
                            .when(label.again, |parts| {
                                parts.child(
                                    div()
                                        .flex_none()
                                        .debug_selector(|| "start-again".into())
                                        .child("again"),
                                )
                            }),
                    )
                    .end_slot(
                        div()
                            .text_color(theme.primary_foreground.opacity(0.6))
                            .child(START_KEYS),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_setup(id, start, Conflicts::Ask, None, cx)
                    })),
            )
            .child(menu(None))
            .into_any_element()
    }

    fn overview_header(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        shown: &[Shown],
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let counts = Counts::of(shown.iter().map(|shown| shown.status));
        let title_row = |title: SharedString, said: String| {
            v_flex()
                .flex_1()
                .min_w(TITLE_MIN)
                .debug_selector(|| "overview-title".into())
                .child(div().truncate().text_title(typography).child(title))
                .child(
                    div()
                        .h(typography.secondary_line)
                        .truncate()
                        .text_size(typography.secondary)
                        .font_features(tabular())
                        .text_color(theme.muted_foreground)
                        .child(said),
                )
        };
        let setup = match self.page.scope() {
            Scope::Setup(id) => fleet.setup(id),
            Scope::All => None,
        };
        let offline: Vec<Account> = shown
            .iter()
            .filter(|shown| launchable(fleet.presence(&shown.account.id())))
            .map(|shown| shown.account.clone())
            .collect();
        let actions = || {
            h_flex()
                .flex_none()
                .min_w_0()
                .gap(theme.space(2.0))
                .debug_selector(|| "overview-actions".into())
        };
        let Some(view) = setup else {
            let launch_offline = (!offline.is_empty()).then(|| {
                Button::new("launch-offline", "Launch offline")
                    .variant(Variant::Ghost)
                    .tooltip(format!("Launches {}", plural(offline.len(), "account")))
                    .on_click(cx.listener(move |this, _, _, cx| this.launch(offline.clone(), cx)))
            });
            let running: Vec<Account> = shown
                .iter()
                .filter(|shown| {
                    fleet.presence(&shown.account.id()).is_some_and(|presence| {
                        presence.running().is_some() || presence.queued().is_some()
                    })
                })
                .map(|shown| shown.account.clone())
                .collect();
            return h_flex()
                .flex_none()
                .gap(theme.space(2.0))
                .px(theme.space(4.0))
                .pt(theme.space(3.0))
                .pb(theme.space(2.0))
                .child(title_row("All accounts".into(), {
                    let (blocked, clear): (Vec<&Shown>, Vec<&Shown>) =
                        shown.iter().partition(|shown| shown.blocker.is_some());
                    Counts::of(clear.iter().map(|shown| shown.status)).said(blocked.len())
                }))
                .child(
                    actions()
                        .children(launch_offline)
                        .when(!running.is_empty(), |row| {
                            row.child(
                                Button::new("stop-running", "Stop all")
                                    .variant(Variant::Ghost)
                                    .tooltip(format!(
                                        "Stops the scripts on {}",
                                        plural(running.len(), "account")
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.stop(running.clone(), cx)
                                    })),
                            )
                        })
                        .child(
                            Button::new("run-script", "Run…")
                                .variant(Variant::Primary)
                                .disabled(shown.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let targets = this.default_targets(cx);
                                    this.open_run(targets, cx)
                                })),
                        ),
                )
                .into_any_element();
        };
        let setup = &view.setup;
        let total = view.members.len();
        let complete = total > 0 && view.done.len() == total;
        let when = view
            .started
            .map(|started| match view.finished.filter(|_| complete) {
                Some(at) => format!("Finished {}", ago(now - at)),
                None => format!("Started {}", ago(now - started)),
            });
        let script = match &view.script {
            Some(SetupScript::Single { name, .. }) => name.to_string(),
            Some(SetupScript::Multiple) => "Multiple scripts".to_owned(),
            None => "No script".to_owned(),
        };
        let said = [script, plural(total, "account")]
            .into_iter()
            .chain(when.clone())
            .collect::<Vec<_>>()
            .join(" · ");
        let failed = shown
            .iter()
            .filter(|shown| shown.status == MemberStatus::Failed)
            .count();
        let needs = shown
            .iter()
            .filter(|shown| shown.status == MemberStatus::NeedsYou)
            .count();
        let progress = (view.started.is_some() && total > 0).then(|| {
            h_flex()
                .gap(theme.space(2.0))
                .child(
                    div().flex_1().child(
                        SegmentedProgress::new(
                            "setup-progress",
                            format!("{} progress", setup.name),
                            total,
                        )
                        .part(view.done.len(), Tone::Success)
                        .part(counts.running, Tone::Neutral)
                        .part(needs, Tone::Attention)
                        .part(failed, Tone::Danger),
                    ),
                )
                .child(figure(
                    theme,
                    format!("{} of {total} done", view.done.len()),
                ))
        });
        let id = setup.id();
        let can_stop = view.running + view.waiting > 0;
        v_flex()
            .flex_none()
            .gap(theme.space(2.0))
            .px(theme.space(4.0))
            .pt(theme.space(3.0))
            .pb(theme.space(2.0))
            .child(
                h_flex()
                    .gap(theme.space(2.0))
                    .child(title_row(setup.name.clone().into(), said))
                    .child(
                        actions()
                            .flex_shrink(1.0)
                            .child(
                                Button::new("edit-setup", "Edit setup")
                                    .variant(Variant::Ghost)
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.edit_setup(id, cx)),
                                    ),
                            )
                            .when(can_stop, |row| {
                                row.child(
                                    Button::new("stop-setup", "Stop")
                                        .variant(Variant::Ghost)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.stop_setup(cx)),
                                        ),
                                )
                            })
                            .child(self.start_controls(theme, view, when, offline, cx)),
                    ),
            )
            .children(progress)
            .into_any_element()
    }

    fn default_targets(&self, cx: &App) -> Vec<AccountId> {
        let marked = self.marked_accounts(cx);
        if !marked.is_empty() {
            return marked.iter().map(Account::id).collect();
        }
        if let Some(id) = self.page.account() {
            return vec![id.clone()];
        }
        let fleet = self.fleet.read(cx).snapshot();
        self.scope_accounts(cx)
            .iter()
            .map(Account::id)
            .filter(|id| {
                fleet
                    .accounts
                    .get(id)
                    .is_some_and(|member| member.status == MemberStatus::Idle)
            })
            .collect()
    }

    fn overview_order(&self, cx: &App) -> (Vec<AccountId>, usize) {
        let fleet = self.fleet.read(cx).snapshot().clone();
        let (blocked, others): (Vec<Shown>, Vec<Shown>) = self
            .shown(&fleet, cx)
            .into_iter()
            .partition(|shown| shown.blocker.is_some());
        let needs = blocked.len();
        let order = blocked
            .iter()
            .chain(&others)
            .map(|shown| shown.account.id())
            .collect();
        (order, needs)
    }

    fn overview_focused(&self, window: &Window) -> bool {
        self.overview_focus.is_focused(window) || self.focus.is_focused(window)
    }

    pub(super) fn overview_key(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !matches!(self.page, Page::Overview(_))
            || !self.overview_focused(window)
            || modifiers.platform
            || modifiers.control
            || modifiers.alt
        {
            return false;
        }
        let (order, needs) = self.overview_order(cx);
        let Some(last) = order.len().checked_sub(1) else {
            return false;
        };
        let at = self
            .cursor
            .as_ref()
            .and_then(|cursor| order.iter().position(|id| id == cursor));
        let columns = self.columns.max(1);
        let key = event.keystroke.key.as_str();
        let to = match (key, at) {
            ("space", Some(at)) => {
                let id = order[at].clone();
                if !self.marked.ids.remove(&id) {
                    self.marked.ids.insert(id.clone());
                    self.check_stale_servers(cx);
                }
                self.marked.anchor = Some(id);
                cx.notify();
                return true;
            }
            ("enter", Some(at)) => {
                self.open_page(order[at].clone(), cx);
                return true;
            }
            ("left" | "right" | "up" | "down", None) => 0,
            ("left", Some(at)) => at.saturating_sub(1),
            ("right", Some(at)) => (at + 1).min(last),
            ("up", Some(at)) if at < needs => at.saturating_sub(1),
            ("up", Some(at)) if at - needs < columns => needs.checked_sub(1).unwrap_or(at),
            ("up", Some(at)) => at - columns,
            ("down", Some(at)) if at < needs => (at + 1).min(last),
            ("down", Some(at)) => (at + columns).min(last),
            _ => return false,
        };
        if modifiers.shift {
            self.marked.ids.extend(at.map(|at| order[at].clone()));
            self.marked.ids.insert(order[to].clone());
            self.check_stale_servers(cx);
        }
        self.cursor = Some(order[to].clone());
        mira_ui::nav::request_reveal(cx);
        cx.notify();
        true
    }

    fn card(
        &self,
        theme: &Theme,
        shown: &Shown,
        grid: &Grid,
        fleet: &FleetSnapshot,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let typography = theme.typography;
        let account = &shown.account;
        let id = account.id();
        let presence = fleet
            .presence(&id)
            .cloned()
            .unwrap_or(Presence::Closed(None));
        let done = shown.status == MemberStatus::Done;
        let face = card(account, &presence, done, now);
        let marked = self.marked.ids.contains(&id);
        let focused = grid.cursor.as_ref() == Some(&id);
        let order = grid.order.clone();
        let open = presence.opened();
        let line = typography.secondary_line + px(2.0);
        let text = |line: &CardLine| {
            div()
                .min_w_0()
                .truncate()
                .text_color(mood_color(theme, line.mood))
                .child(match &line.activity {
                    Some(message) => format!("{} · {message}", line.text).into(),
                    None => line.text.clone(),
                })
        };
        let aside = |text: SharedString| {
            div()
                .flex_none()
                .font_features(tabular())
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let shown_line = |key: &'static str, line: &CardLine| {
            let key = SharedString::from(format!("{key}-{}", account.username));
            let selector = key.clone();
            let placement = Placement::new(Side::Bottom, Align::Start);
            let said: AnyElement = match (&line.detail, &line.path) {
                (Some((title, message)), path) => HoverCard::new(key, title.clone())
                    .placement(placement)
                    .when_some(path.clone(), |card, path| card.path_row("Script", path))
                    .row("Error", message.clone(), Tone::Danger)
                    .child(text(line))
                    .into_any_element(),
                (None, Some(path)) => HoverCard::new(key, account.name.clone())
                    .placement(placement)
                    .path_row("Script", path.clone())
                    .when_some(line.activity.clone(), |card, message| {
                        card.row("Activity", message, Tone::Neutral)
                    })
                    .child(text(line))
                    .into_any_element(),
                (None, None) => text(line).into_any_element(),
            };
            h_flex()
                .min_w_0()
                .h(line_height(typography))
                .gap(layout.space(2.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .debug_selector(move || format!("{selector}-line"))
                        .child(said),
                )
                .children(line.time.clone().map(aside))
        };
        let job = match &face.job {
            CardJob::Loading(Some(percent)) => Some(
                h_flex().h(line_height(typography)).child(
                    div().flex_1().child(
                        SegmentedProgress::new(
                            SharedString::from(format!("loading-{}", account.username)),
                            format!("Loading {}", account.name),
                            100,
                        )
                        .part(usize::from(*percent), Tone::Success),
                    ),
                ),
            ),
            CardJob::Loading(None) => None,
            CardJob::Line(line) if line.text.is_empty() && line.time.is_none() => None,
            CardJob::Line(line) => Some(shown_line("card-job", line)),
        };
        let held = face.held.as_ref().map(|line| shown_line("card-held", line));
        let place = (!face.place.text.is_empty()).then(|| shown_line("card-place", &face.place));
        let who = face.who.clone().map(|who| {
            div()
                .h(line_height(typography))
                .min_w_0()
                .truncate()
                .text_color(theme.muted_foreground)
                .child(who)
        });
        let this = cx.weak_entity();
        let items = account_menu(this, account.clone(), face.actions.clone(), open);
        let clicked = id.clone();
        let element = v_flex()
            .id(SharedString::from(format!("account-{}", account.username)))
            .debug_selector({
                let username = account.username.clone();
                move || format!("card-{username}")
            })
            .relative()
            .h_full()
            .min_w_0()
            .min_h(card_height(theme))
            .gap(layout.space(1.0))
            .p(layout.space(3.0))
            .rounded(theme.radius.control)
            .border_1()
            .pointer_cursor(theme)
            .map(|card| {
                if marked {
                    let tint = theme
                        .primary
                        .opacity(if theme.dark_mode { 0.1 } else { 0.05 });
                    card.border_color(theme.ring).bg(tint)
                } else {
                    card.border_color(theme.surface_edge())
                        .bg(theme.card)
                        .hover(|card| card.border_color(theme.border))
                }
            })
            .role(Role::Button)
            .aria_label(account.name.clone())
            .aria_description(face.state.clone())
            .aria_toggled(if marked {
                Toggled::True
            } else {
                Toggled::False
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.overview_focus, cx);
                let modifiers = event.modifiers();
                if modifiers.platform || modifiers.shift {
                    this.mark(clicked.clone(), modifiers, &order, cx);
                } else {
                    this.open_page(clicked.clone(), cx);
                }
            }))
            .when(focused, |card| {
                card.child(theme.focus_ring(theme.radius.control))
            })
            .child(
                h_flex()
                    .min_w_0()
                    .h(typography.body_line)
                    .gap(layout.space(2.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when(!open, |name| name.text_color(theme.muted_foreground))
                            .child(account.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_caption(typography)
                            .font_features(tabular())
                            .text_color(status_color(theme, shown.status))
                            .child(face.state.clone()),
                    ),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .text_size(typography.secondary)
                    .line_height(line)
                    .flex_1()
                    .children(job)
                    .children(held)
                    .children(place)
                    .children(who),
            );
        ContextMenu::new(
            SharedString::from(format!("account-menu-{}", account.username)),
            "Account actions",
        )
        .items(move |window, cx| items(window, cx))
        .child(element)
        .into_any_element()
    }

    fn overview(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        now: Instant,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let typography = theme.typography;
        let shown = self.shown(fleet, cx);
        let header = self.overview_header(theme, fleet, &shown, now, cx);
        let (blocked, others): (Vec<&Shown>, Vec<&Shown>) =
            shown.iter().partition(|shown| shown.blocker.is_some());
        let grid = Grid {
            order: blocked
                .iter()
                .chain(&others)
                .map(|shown| shown.account.id())
                .collect(),
            cursor: self.cursor.clone().filter(|_| {
                self.overview_focused(window) && mira_ui::nav::keyboard_input(window, cx)
            }),
        };
        let needs: Vec<AnyElement> = blocked
            .iter()
            .filter_map(|shown| {
                let blocker = shown.blocker.as_ref()?;
                let tab = tab_of(fleet, &shown.account.id());
                Some(self.needs_row(&shown.account, blocker, tab, &grid, theme, cx))
            })
            .enumerate()
            .map(|(index, row)| {
                div()
                    .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                    .child(row)
                    .into_any_element()
            })
            .collect();
        let cards: Vec<AnyElement> = others
            .iter()
            .map(|shown| self.card(theme, shown, &grid, fleet, now, cx))
            .collect();
        let marked = self.marked_accounts(cx);
        let bar = !marked.is_empty();
        let heading = |label: &'static str, count: usize| {
            h_flex()
                .flex_none()
                .gap(theme.space(2.0))
                .px(theme.space(4.0))
                .pt(theme.space(3.0))
                .pb(theme.space(1.5))
                .text_caption(typography)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(label)
                .child(figure(theme, count.to_string()))
        };
        let empty = shown.is_empty().then(|| {
            let content = match self.setup(cx) {
                Some(setup) => {
                    let id = setup.id();
                    Empty::new(
                        "No accounts in this setup",
                        "Edit the setup to choose its accounts.",
                    )
                    .action(
                        Button::new("edit-empty-setup", "Edit setup")
                            .on_click(cx.listener(move |this, _, _, cx| this.edit_setup(id, cx))),
                    )
                }
                None => Empty::new("No accounts yet", "Add an account to launch it from here.")
                    .action(
                        Button::new("add-first-account", "Add account")
                            .variant(Variant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                    ),
            };
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(content)
        });
        let body = (!shown.is_empty()).then(|| {
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .id("overview")
                        .track_focus(&self.overview_focus)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.grid_scroll)
                        .pb(if bar { BAR_ROOM } else { layout.space(3.0) })
                        .when(!needs.is_empty(), |body| {
                            body.child(heading("Needs you", needs.len()))
                                .child(
                                    v_flex()
                                        .id("needs-you")
                                        .flex_none()
                                        .role(Role::List)
                                        .aria_label("Needs you")
                                        .mx(layout.space(3.0))
                                        .rounded(theme.radius.panel)
                                        .border_1()
                                        .border_color(theme.border)
                                        .bg(theme.card)
                                        .overflow_hidden()
                                        .children(needs),
                                )
                                .when(!cards.is_empty(), |body| {
                                    body.child(heading("Other accounts", cards.len()))
                                })
                        })
                        .when(!cards.is_empty(), |body| {
                            body.child(
                                div()
                                    .id("accounts-grid")
                                    .flex_none()
                                    .grid()
                                    .grid_cols(self.columns as u16)
                                    .content_start()
                                    .gap(layout.space(2.0))
                                    .px(layout.space(3.0))
                                    .pt(layout.space(1.0))
                                    .children(cards),
                            )
                        }),
                )
                .child(Scrollbar::new(
                    "overview-scrollbar",
                    self.grid_scroll.clone(),
                ))
                .when(bar, |body| {
                    body.child(self.bulk_bar(theme, fleet, marked, cx))
                })
        });
        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .children(empty)
            .children(body)
            .into_any_element()
    }

    fn bulk_bar(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        marked: Vec<Account>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = marked.len();
        let presence = |account: &Account| fleet.presence(&account.id());
        let launchable: Vec<Account> = marked
            .iter()
            .filter(|account| launchable(presence(account)))
            .cloned()
            .collect();
        let open: Vec<Account> = marked
            .iter()
            .filter(|account| presence(account).is_some_and(Presence::opened))
            .cloned()
            .collect();
        let busy = marked.iter().any(|account| {
            presence(account)
                .is_some_and(|presence| presence.running().is_some() || presence.queued().is_some())
        });
        let button = |id: &'static str, label: &'static str| {
            Button::new(id, label)
                .variant(Variant::Ghost)
                .size(Size::Small)
        };
        let stopped = marked.clone();
        let ids: std::collections::HashSet<AccountId> = marked.iter().map(Account::id).collect();
        let saved: Option<Option<String>> = {
            let mut servers = marked.iter().map(|account| account.server.clone());
            let first = servers.next();
            first.filter(|first| servers.all(|server| server == *first))
        };
        let this = cx.weak_entity();
        let pick: PickServer = Rc::new(move |server, _, cx| {
            let ids = ids.clone();
            this.update(cx, |manager, cx| manager.set_servers(ids, server, cx))
                .ok();
        });
        let server = self.server_menu(
            "bulk-server",
            "Server",
            saved.as_ref().and_then(Option::as_deref),
            pick,
            Variant::Ghost,
            cx,
        );
        let shown_setup = match self.page.scope() {
            Scope::Setup(id) => Some(id),
            Scope::All => None,
        };
        let setups: Vec<(SetupId, SharedString)> = fleet
            .setups
            .iter()
            .filter(|view| Some(view.setup.id()) != shown_setup)
            .map(|view| (view.setup.id(), view.setup.name.clone().into()))
            .collect();
        let this = cx.weak_entity();
        let add = DropdownMenu::new("bulk-add-to-setup")
            .max_height(px(320.0))
            .align(Align::Center)
            .trigger(
                button("bulk-add-to-setup-trigger", "Add to setup")
                    .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)),
            )
            .items(move |_, _| {
                let item = |label: SharedString, run: MenuRun| {
                    let this = this.clone();
                    MenuItem::action(label, move |_, cx| {
                        this.update(cx, |manager, cx| run(manager, cx)).ok();
                    })
                };
                let mut items: Vec<MenuItem> = setups
                    .iter()
                    .map(|(id, name)| {
                        let id = *id;
                        item(
                            format!("{name}…").into(),
                            Rc::new(move |manager, cx| manager.add_to_setup(id, cx)),
                        )
                    })
                    .collect();
                if !items.is_empty() {
                    items.push(MenuItem::separator());
                }
                items.push(item(
                    "New setup…".into(),
                    Rc::new(|manager, cx| manager.new_setup(cx)),
                ));
                items
            });
        h_flex()
            .absolute()
            .bottom(theme.space(3.0))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                theme
                    .floating_bar()
                    .id("bulk-bar")
                    .debug_selector(|| "bulk-bar".into())
                    .role(Role::Toolbar)
                    .aria_label("Selected accounts")
                    .items_center()
                    .child(
                        div()
                            .pr(theme.space(2.0))
                            .font_features(tabular())
                            .child(format!("{count} selected")),
                    )
                    .child(
                        button("bulk-run", "Run…").on_click(cx.listener(|this, _, _, cx| {
                            let targets = this.default_targets(cx);
                            this.open_run(targets, cx)
                        })),
                    )
                    .when(!launchable.is_empty(), |bar| {
                        bar.child(button("bulk-launch", "Launch").on_click(
                            cx.listener(move |this, _, _, cx| this.launch(launchable.clone(), cx)),
                        ))
                    })
                    .when(busy, |bar| {
                        bar.child(button("bulk-stop", "Stop").on_click(
                            cx.listener(move |this, _, _, cx| this.stop(stopped.clone(), cx)),
                        ))
                    })
                    .when(!open.is_empty(), |bar| {
                        bar.child(button("bulk-close", "Close").on_click(
                            cx.listener(move |this, _, _, cx| this.close(open.clone(), cx)),
                        ))
                    })
                    .child(server)
                    .child(add)
                    .child(
                        Button::icon("bulk-clear", Icon::X, "Clear selection")
                            .variant(Variant::Ghost)
                            .size(Size::Small)
                            .tooltip("Clear selection (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| this.clear_marks(cx))),
                    ),
            )
    }

    fn form(&self, theme: &Theme, form: &Form, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let (username, password, other) = match form.error.clone() {
            Some(Problem::Username(message)) => (Some(message), None, None),
            Some(Problem::Password(message)) => (None, Some(message), None),
            Some(Problem::Other(message)) => (None, None, Some(message)),
            None => (None, None, None),
        };
        let this = cx.weak_entity();
        let pick: PickServer = Rc::new(move |server, _, cx| {
            this.update(cx, |manager, cx| {
                if let Some(form) = &mut manager.form {
                    form.server = server;
                }
                cx.notify();
            })
            .ok();
        });
        let servers = ServerDirectory::servers(cx).to_vec();
        let current = form.server.clone();
        let stats = current.as_deref().and_then(|name| {
            servers
                .iter()
                .find(|server| server.name == name)
                .map(|server| server_stats(server, theme))
        });
        let server = DropdownMenu::new("account-server-choice")
            .max_height(px(320.0))
            .trigger(
                Button::new(
                    "account-server-choice-trigger",
                    current.clone().unwrap_or_else(|| NO_SERVER.into()),
                )
                .variant(Variant::Outline)
                .w_full()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(layout.space(1.5))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(current.is_none(), |label| {
                                    label
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme.muted_foreground)
                                })
                                .child(current.clone().unwrap_or_else(|| NO_SERVER.into())),
                        )
                        .child(div().flex_1())
                        .children(stats)
                        .child(small_icon(Icon::ChevronDown, theme.muted_foreground)),
                ),
            )
            .items(move |_, cx| {
                server_items(&servers, Some(current.as_deref()), cx.theme(), &pick)
            });
        let checking = matches!(
            ServerDirectory::status(cx),
            ServerCheckStatus::Idle | ServerCheckStatus::Running
        );
        let refresh = Button::icon("refresh-servers", Icon::RefreshCw, "Refresh servers")
            .variant(Variant::Ghost)
            .size(Size::XSmall)
            .icon_size(px(14.0))
            .busy(checking)
            .disabled(!checking && !ServerDirectory::status(cx).ready())
            .on_click(cx.listener(|_, _, _, cx| ServerDirectory::refresh(cx)));
        let body =
            v_flex()
                .gap(layout.space(4.0))
                .child(
                    h_flex()
                        .items_start()
                        .gap(layout.space(3.0))
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Username", form.username.clone()).error(username),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Password", form.password.clone()).error(password),
                            ),
                        ),
                )
                .child(
                    Field::new("Display name", form.name.clone()).end_slot(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child("Optional"),
                    ),
                )
                .child(
                    Field::new("Login server", server).end_slot(
                        h_flex()
                            .h(typography.secondary_line)
                            .gap(layout.space(1.5))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(theme.muted_foreground)
                                    .child(server_note(ServerDirectory::status(cx))),
                            )
                            .child(refresh),
                    ),
                )
                .children(other.map(|error| {
                    div()
                        .text_size(typography.secondary)
                        .text_color(theme.destructive)
                        .child(error)
                }));
        let close = cx.listener(|this, _: &(), _, cx| this.close_form(cx));
        let removable = form.editing.as_ref().and_then(|id| {
            AccountsStore::read(cx)
                .account(id)
                .cloned()
                .map(|account| (account, super::busy(id, "removing it", cx)))
        });
        Dialog::new(
            "account-form",
            form.open,
            if form.editing.is_some() {
                "Edit account"
            } else {
                "Add account"
            },
        )
        .body(body)
        .when_some(removable, |dialog, (account, busy)| {
            dialog.footer_start_slot(
                Button::new("remove-account", "Remove account…")
                    .variant(Variant::Ghost)
                    .disabled(busy.is_some())
                    .when_some(busy, |button, busy| button.tooltip(busy))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_form(cx);
                        this.ask(
                            Ask::Remove {
                                account: account.clone(),
                            },
                            cx,
                        )
                    })),
            )
        })
        .action(
            Button::new("cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
        )
        .action(
            Button::new("save", "Save")
                .variant(Variant::Primary)
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        )
        .on_close(move |window, cx| close(&(), window, cx))
    }

    fn confirmation(
        &self,
        confirm: &Confirming,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dismiss = cx.listener(|this, _: &(), _, cx| this.dismiss(cx));
        let cancel = || {
            Button::new("confirm-cancel", "Cancel")
                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                .into_any_element()
        };
        let choose = |id: &'static str, label: String, variant: Variant, choice: bool| {
            Button::new(id, label)
                .variant(variant)
                .on_click(cx.listener(move |this, _, _, cx| this.confirm(choice, cx)))
                .into_any_element()
        };
        let (title, description, actions): (String, String, Vec<AnyElement>) = match &confirm.ask {
            Ask::Start {
                name, conflicts, ..
            } => {
                let conflicts = &conflicts.names;
                let one = conflicts.len() == 1;
                (
                    format!("Start {name}?"),
                    match conflicts.as_slice() {
                        [one] => format!(
                            "{one} is running a different script or using different inputs."
                        ),
                        many => format!(
                            "{} are running different scripts or using different inputs.",
                            join_names(many)
                        ),
                    },
                    vec![
                        choose(
                            "confirm-leave",
                            (if one {
                                "Leave it running"
                            } else {
                                "Leave them running"
                            })
                            .into(),
                            Variant::Outline,
                            false,
                        ),
                        choose(
                            "confirm-replace",
                            (if one {
                                "Replace script"
                            } else {
                                "Replace scripts"
                            })
                            .into(),
                            Variant::Primary,
                            true,
                        ),
                    ],
                )
            }
            Ask::Run {
                script, conflicts, ..
            } => {
                let one = conflicts.len() == 1;
                (
                    format!("Run {}?", script_catalog::name(script, cx)),
                    match conflicts.as_slice() {
                        [(name, running)] => format!("{name} is already running {running}."),
                        many => format!(
                            "{} are running different scripts or using different inputs.",
                            join_names(
                                &many
                                    .iter()
                                    .map(|(name, _)| name.clone())
                                    .collect::<Vec<_>>()
                            )
                        ),
                    },
                    vec![
                        cancel(),
                        choose(
                            "confirm-replace",
                            (if one {
                                "Replace script"
                            } else {
                                "Replace scripts"
                            })
                            .into(),
                            Variant::Primary,
                            true,
                        ),
                    ],
                )
            }
            Ask::Stop {
                title,
                description,
                many,
                ..
            } => (
                title.clone(),
                description.clone(),
                vec![
                    cancel(),
                    choose(
                        "confirm-stop",
                        (if *many { "Stop scripts" } else { "Stop script" }).into(),
                        Variant::Danger,
                        true,
                    ),
                ],
            ),
            Ask::Clear { name, waiting, .. } => (
                format!("Clear {name}'s queue?"),
                format!(
                    "This removes {} waiting in Up next. A running script keeps running.",
                    plural(*waiting, "script")
                ),
                vec![
                    cancel(),
                    choose("confirm-clear", "Clear queue".into(), Variant::Danger, true),
                ],
            ),
            Ask::Skip { name, script, .. } => (
                format!("Skip {script}?"),
                format!("This stops {script} on {name}. The queue moves on to the next script."),
                vec![
                    cancel(),
                    choose("confirm-skip", "Skip script".into(), Variant::Danger, true),
                ],
            ),
            Ask::Close {
                targets, running, ..
            } => (
                match targets.as_slice() {
                    [one] => format!("Close {}?", one.name),
                    many => format!("Close {} accounts?", many.len()),
                },
                match (targets.len(), running) {
                    (1, _) => "This stops its running script and logs it out.".to_owned(),
                    (_, 1) => "This stops 1 running script and logs them all out.".to_owned(),
                    (_, count) => {
                        format!("This stops {count} running scripts and logs them all out.")
                    }
                },
                vec![
                    cancel(),
                    choose(
                        "confirm-close",
                        (if targets.len() == 1 {
                            "Close account"
                        } else {
                            "Close accounts"
                        })
                        .into(),
                        Variant::Danger,
                        true,
                    ),
                ],
            ),
            Ask::Remove { account } => (
                format!("Remove {}?", account.name),
                format!(
                    "This deletes the saved login and settings for {} and takes it out of any \
                     setups.",
                    account.name
                ),
                vec![
                    cancel(),
                    choose(
                        "confirm-remove",
                        "Remove account".into(),
                        Variant::Danger,
                        true,
                    ),
                ],
            ),
            Ask::Delete { original, .. } => (
                format!("Delete {}?", original.name),
                format!(
                    "The accounts in {} stay in Mira. Only the setup is deleted.",
                    original.name
                ),
                vec![
                    cancel(),
                    choose(
                        "confirm-delete",
                        "Delete setup".into(),
                        Variant::Danger,
                        true,
                    ),
                ],
            ),
        };
        actions
            .into_iter()
            .fold(
                Dialog::new("confirm", confirm.open, title)
                    .alert()
                    .description(description),
                |dialog, action| dialog.action(action),
            )
            .on_close(move |window, cx| dismiss(&(), window, cx))
    }
}

fn line_height(typography: mira_ui::theme::Typography) -> gpui::Pixels {
    typography.secondary_line + px(2.0)
}

type Items = Rc<dyn Fn(&mut Window, &mut App) -> Vec<MenuItem>>;

fn account_menu(
    this: WeakEntity<Manager>,
    account: Account,
    actions: Vec<CardAction>,
    open: bool,
) -> Items {
    Rc::new(move |_, cx| {
        let item = |label: &'static str, run: MenuRun| {
            let this = this.clone();
            MenuItem::action(label, move |_, cx| {
                this.update(cx, |manager, cx| run(manager, cx)).ok();
            })
        };
        let target = account.clone();
        let mut items = vec![item(
            "Open",
            Rc::new(move |manager, cx| manager.open_page(target.id(), cx)),
        )];
        let mut acts: Vec<CardAction> = actions
            .iter()
            .copied()
            .filter(|action| *action != CardAction::EditLogin)
            .collect();
        if open && !acts.contains(&CardAction::Show) {
            acts.push(CardAction::Show);
        }
        for action in acts {
            let target = account.clone();
            items.push(item(
                action.label(),
                Rc::new(move |manager, cx| manager.perform(action, &target, cx)),
            ));
        }
        let target = account.clone();
        items.push(item(
            "Run…",
            Rc::new(move |manager, cx| manager.open_run(vec![target.id()], cx)),
        ));
        if open {
            let target = account.clone();
            items.push(item(
                "Close",
                Rc::new(move |manager, cx| manager.close(vec![target.clone()], cx)),
            ));
        }
        let edited = account.clone();
        items.extend([
            MenuItem::separator(),
            item(
                "Edit account…",
                Rc::new(move |manager, cx| manager.edit(Some(&edited), cx)),
            ),
        ]);
        let removed = account.clone();
        let mut remove = item(
            "Remove account…",
            Rc::new(move |manager, cx| {
                manager.ask(
                    Ask::Remove {
                        account: removed.clone(),
                    },
                    cx,
                )
            }),
        )
        .danger();
        if let Some(blocked) = super::busy(&account.id(), "removing it", cx) {
            remove = remove.disabled(true).description(blocked);
        }
        items.push(remove);
        items
    })
}

fn setup_menu(this: &WeakEntity<Manager>, id: SetupId) -> Vec<MenuItem> {
    let item = |label: &'static str, run: fn(&mut Manager, SetupId, &mut Context<Manager>)| {
        let this = this.clone();
        MenuItem::action(label, move |_, cx| {
            this.update(cx, |manager, cx| run(manager, id, cx)).ok();
        })
    };
    vec![
        item("Edit setup…", Manager::edit_setup),
        item("Duplicate", Manager::duplicate_setup),
        item("Schedule…", |manager, id, cx| {
            manager.edit_schedule(id, cx)
        }),
        MenuItem::separator(),
        item("Delete…", Manager::ask_delete).danger(),
    ]
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let hours: LazyCell<Hours> = LazyCell::new(Hours::of_this_mac);
        let now = Instant::now();
        let fleet: Arc<FleetSnapshot> = self.fleet.read(cx).snapshot().clone();
        let started = match self.page.scope() {
            Scope::Setup(id) => fleet.setup(id).is_some_and(|view| view.started.is_some()),
            Scope::All => false,
        };
        self.keep_clock(started || fleet.timed, cx);
        self.columns = theme.account_columns(window.viewport_size().width - layout.sidebar);
        mira_ui::nav::set_scroll_root(&self.grid_scroll, window, cx);
        let title_bar = self.title_bar(window, cx);
        let loaded = AccountsStore::read(cx).open_error().is_none();
        let sidebar = loaded.then(|| self.sidebar(&theme, &fleet, &hours, now, cx));
        let content = match AccountsStore::read(cx).open_error() {
            Some(error) => {
                let path = AccountsStore::read(cx).path().to_owned();
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        Empty::new("Couldn't load your accounts", error.clone())
                            .action(
                                Button::new("accounts-retry", "Try again")
                                    .variant(Variant::Primary)
                                    .on_click(cx.listener(|_, _, _, cx| AccountsStore::reload(cx))),
                            )
                            .action(
                                Button::new("accounts-show", "Show in Finder")
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            ),
                    )
                    .into_any_element()
            }
            None => {
                let page = match self.page.account().cloned() {
                    Some(id) => {
                        let account = AccountsStore::read(cx).account(&id).cloned();
                        match account {
                            Some(account) => self.account_page(&theme, &fleet, &account, now, cx),
                            None => self.overview(&theme, &fleet, now, window, cx),
                        }
                    }
                    None => self.overview(&theme, &fleet, now, window, cx),
                };
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children(self.notice.as_ref().map(|notice| {
                        div()
                            .flex_none()
                            .px(layout.space(3.0))
                            .pt(layout.space(2.0))
                            .child(Alert::new("notice", Tone::Danger, notice.text.clone()))
                    }))
                    .child(page)
                    .into_any_element()
            }
        };
        let form = self.form.as_ref().map(|form| self.form(&theme, form, cx));
        let schedule = self
            .schedule
            .as_ref()
            .map(|form| self.schedule_dialog(&theme, form, *hours, cx));
        let run = self
            .run
            .as_ref()
            .map(|run| self.run_dialog(run, &theme, window, cx));
        let setup_form = self
            .setup_form
            .as_ref()
            .map(|form| self.setup_dialog(form, &theme, window, cx));
        let confirmation = self
            .confirm
            .as_ref()
            .map(|confirm| self.confirmation(confirm, cx));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(format!("{FOCUS_SCOPE} {}", super::CONTEXT).as_str())
            .id("manager")
            .role(Role::Group)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .when(loaded && !self.dialog_open(), |root| {
                root.on_action(cx.listener(|this, _: &AddAccount, _, cx| this.edit(None, cx)))
                    .on_action(cx.listener(|this, _: &NewSetup, _, cx| this.new_setup(cx)))
                    .on_action(cx.listener(|this, _: &StartSetup, _, cx| this.start_current(cx)))
                    .on_action(
                        cx.listener(|this, _: &text_field::SelectAll, _, cx| this.mark_all(cx)),
                    )
                    .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.dismiss_key(cx)))
            })
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    this.prompt_armed = true;
                }
            }))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(title_bar)
            .children(schedules::paused_by(cx).map(|problem| {
                let recovery = match problem {
                    script_inputs::RecoveryProblem::Unsupported => {
                        "Update Mira to read saved inputs."
                    }
                    _ => "Open View → Client, then View → Scripts to recover saved inputs.",
                };
                let message = format!("{recovery} {}", schedules::RECOVERY_WARNING);
                div()
                    .flex_none()
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .child(
                        Alert::new("paused-schedules", Tone::Warning, "Schedules paused")
                            .body(message),
                    )
            }))
            .children(schedules::unsaved(cx).map(|warning| {
                div()
                    .flex_none()
                    .px(layout.space(3.0))
                    .pb(layout.space(2.0))
                    .child(Alert::new("unsaved-schedules", Tone::Danger, warning))
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(content),
            )
            .children(
                self.dotnet
                    .as_ref()
                    .and_then(|notice| notice.layer(window, cx)),
            )
            .children(form)
            .children(schedule)
            .children(run)
            .children(setup_form)
            .children(confirmation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_each_status_once_and_skips_empty_ones() {
        let counts = Counts::of([
            MemberStatus::Running,
            MemberStatus::Starting,
            MemberStatus::NeedsYou,
            MemberStatus::Failed,
            MemberStatus::Idle,
            MemberStatus::NotOpen,
            MemberStatus::NotOpen,
        ]);
        assert_eq!(counts.said(0), "2 running · 1 idle · 2 not open");
        assert_eq!(Counts::of([]).said(0), "");
        assert_eq!(
            Counts::of([MemberStatus::Idle]).said(2),
            "2 need you · 1 idle"
        );
        assert_eq!(Counts::of([]).said(1), "1 needs you");
    }
}
