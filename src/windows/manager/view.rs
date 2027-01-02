use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Theme, Tone,
    components::Empty,
    h_flex,
    primitives::{
        Alert, Align, Button, Dialog, DropdownMenu, Field, Icon, Kbd, MenuItem, Placement, Side,
        Signal, Tab, Tabs, ToggleGroup,
        button::{Size, Variant},
        icon, text_field,
    },
    theme::{TEXT_BODY, tabular},
    v_flex,
};

use super::{
    AddAccount, Ask, ClientMode, DialogState, Form, Manager, NewSetup, OpenSearch, PickServer,
    Problem, Scope, ServerCheckStatus, ServerDirectory, join_names,
    overview::{need_you, small},
    plural,
    schedule::problem,
    server_note,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, account_settings, setups::SetupId},
    domain::grabber::grouped,
    fleet::view::FleetSnapshot,
    net, schedules, settings,
    tabs::script_catalog,
    windows::{
        capitalized,
        client::{
            CloseSession, ToggleSidebar, bar_icon_button, drag_area, games_close,
            traffic_lights_inset,
        },
        redacted,
        shortcuts::keys_for,
        updates,
    },
};

const NO_SERVER: &str = "Choose server";
const SEARCH_BAR: Pixels = px(320.0);
pub(super) const FADE: Pixels = px(24.0);
const FOUR_CHOICES: Pixels = px(440.0);

pub(super) fn server_items(
    servers: &[net::Server],
    current: Option<Option<&str>>,
    pick: &PickServer,
    cx: &App,
) -> Vec<MenuItem> {
    let theme = cx.theme();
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
        items.push(MenuItem::action("No servers found", |_, _| {}).disabled(true));
    }
    items
}

fn server_stats(server: &net::Server, theme: &Theme) -> Div {
    h_flex()
        .flex_none()
        .gap(theme.space(3.0))
        .ml(theme.space(4.0))
        .children(server.members.then(|| members_only(theme)))
        .child(server_load(server, theme))
}

pub(super) fn members_only(theme: &Theme) -> Div {
    div()
        .flex_none()
        .text_size(small(theme))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.warning)
        .child("Members")
}

fn server_limit(server: &net::Server) -> Option<&'static str> {
    if !server.online {
        Some("Offline")
    } else if server.players >= server.capacity {
        Some("Full")
    } else {
        None
    }
}

pub(super) fn server_players(server: &net::Server) -> SharedString {
    server_limit(server)
        .map(SharedString::from)
        .unwrap_or_else(|| grouped(server.players.try_into().unwrap_or(i32::MAX)).into())
}

pub(super) fn server_load(server: &net::Server, theme: &Theme) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    let ping = server.ping.map(|ping| ping.as_millis());
    h_flex()
        .flex_none()
        .gap(layout.space(3.0))
        .text_size(typography.secondary)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .child(server_players(server))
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

pub(super) fn targets_item(
    this: &WeakEntity<Manager>,
    targets: &[Account],
    label: impl Into<SharedString>,
    run: impl Fn(&mut Manager, Vec<Account>, &mut Window, &mut Context<Manager>) + 'static,
) -> MenuItem {
    let this = this.clone();
    let targets = targets.to_vec();
    MenuItem::action(label, move |window, cx| {
        this.update(cx, |manager, cx| run(manager, targets.clone(), window, cx))
            .ok();
    })
}

pub(super) type Items = Rc<dyn Fn(&mut Window, &mut App) -> Vec<MenuItem>>;

pub(super) fn back_link(
    theme: &Theme,
    to: SharedString,
    back: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let quiet = theme.muted_foreground;
    let link = Button::new("back", to.clone())
        .variant(Variant::Ghost)
        .size(Size::Small)
        .flex_initial()
        .min_w_0()
        .px(theme.space(1.5))
        .rounded(theme.radius.small)
        .text_size(small(theme))
        .font_weight(FontWeight::NORMAL)
        .text_color(quiet)
        .child(icon(Icon::ChevronLeft, quiet).flex_none().size(px(12.0)))
        .child(div().min_w_0().truncate().child(to))
        .on_click(back);
    h_flex()
        .min_w_0()
        .ml(-theme.space(1.5))
        .occlude()
        .debug_selector(|| "back-link".into())
        .child(link)
}

pub(super) fn title(theme: &Theme, text: impl IntoElement) -> Div {
    div()
        .text_size(theme.typography.body + px(2.0))
        .line_height(theme.layout.control)
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

pub(super) fn list_fade(color: Hsla, scrolled: Pixels) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(scrolled.clamp(px(0.0), FADE))
        .bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(color, 0.0),
            gpui::linear_color_stop(color.opacity(0.0), 1.0),
        ))
}

fn sidebar_action(
    theme: &Theme,
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    keys: &'static str,
) -> Button {
    Button::new(id, label)
        .variant(Variant::Ghost)
        .w_full()
        .child(
            h_flex()
                .flex_1()
                .gap(theme.space(2.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.sidebar_foreground)
                .child(icon(glyph, theme.sidebar_foreground))
                .child(div().flex_1().child(label))
                .child(Kbd::hint(keys)),
        )
}

fn setup_menu(this: &WeakEntity<Manager>, id: SetupId) -> Vec<MenuItem> {
    let item = |label: &'static str,
                run: fn(&mut Manager, SetupId, &mut Window, &mut Context<Manager>)| {
        let this = this.clone();
        MenuItem::action(label, move |window, cx| {
            this.update(cx, |manager, cx| run(manager, id, window, cx))
                .ok();
        })
    };
    vec![
        item("Edit", Manager::edit_setup),
        item("Duplicate", |manager, id, _, cx| {
            manager.duplicate_setup(id, cx)
        }),
        MenuItem::separator(),
        item("Delete…", |manager, id, _, cx| manager.ask_delete(id, cx)).danger(),
    ]
}

impl<T> DialogState<T> {
    fn dialog(&self, id: &'static str, open: impl FnOnce(&T) -> AnyElement) -> Option<AnyElement> {
        match self {
            Self::Unused => None,
            Self::Open(value) => Some(open(value)),
            Self::Closed => Some(Dialog::new(id, false, "").into_any_element()),
        }
    }
}

impl Manager {
    pub(super) fn sidebar_width(&self, theme: &Theme, cx: &App) -> Pixels {
        if settings::manager_sidebar(cx) {
            theme.layout.sidebar
        } else {
            px(0.0)
        }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        settings::set_manager_sidebar(!settings::manager_sidebar(cx), cx);
        cx.notify();
    }

    fn lead(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = theme.layout;
        let open = settings::manager_sidebar(cx);
        let (glyph, label) = if open {
            (Icon::SidebarOpen, "Hide sidebar")
        } else {
            (Icon::Sidebar, "Show sidebar")
        };
        let update = (!open).then(|| updates::dot(cx)).flatten().map(|dot| {
            dot.top(px(0.0))
                .right(px(-1.0))
                .opacity(updates::arrival(window, cx))
        });
        let toggle = bar_icon_button("sidebar-toggle", glyph, label)
            .when_some(keys_for(&ToggleSidebar, cx), Button::shortcut)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)));
        h_flex()
            .absolute()
            .top_0()
            .left(traffic_lights_inset(window))
            .h(layout.chrome)
            .gap(layout.space(1.5))
            .child(
                div()
                    .relative()
                    .occlude()
                    .debug_selector(|| "manager-toggle".into())
                    .child(toggle)
                    .children(update),
            )
            .when(open, |lead| {
                lead.child(div().font_weight(FontWeight::SEMIBOLD).child("Manager"))
            })
    }

    pub(super) fn pane_top(&self, theme: &Theme, cx: &App) -> Div {
        let layout = theme.layout;
        let above = if settings::manager_sidebar(cx) {
            (layout.chrome - layout.control) / 2.0
        } else {
            px(0.0)
        };
        h_flex()
            .flex_none()
            .items_start()
            .px(layout.space(4.0))
            .pt(above)
            .pb(layout.space(2.0))
    }

    pub(super) fn search_line(
        &self,
        theme: &Theme,
        here: impl IntoElement,
        tools: Option<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let beside_toggle = traffic_lights_inset(window) + layout.control_sm + layout.space(3.0);
        let search = Button::new("open-search", "Search")
            .variant(Variant::Outline)
            .w(SEARCH_BAR.min(window.viewport_size().width * 0.3))
            .child(
                h_flex()
                    .flex_1()
                    .gap(layout.space(1.5))
                    .text_size(small(theme))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.muted_foreground)
                    .child(icon(Icon::Search, theme.muted_foreground))
                    .child(div().flex_1().child("Search"))
                    .child(Kbd::hint("⌘K")),
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)));
        let side = || h_flex().flex_1().flex_basis(px(0.0)).min_w_0();
        h_flex()
            .flex_none()
            .h(layout.chrome + layout.space(1.0))
            .pb(layout.space(1.0))
            .gap(layout.space(4.0))
            .child(side().child(h_flex().min_w_0().pl(beside_toggle).child(here)))
            .child(
                div()
                    .flex_none()
                    .occlude()
                    .debug_selector(|| "manager-search".into())
                    .child(search),
            )
            .child(
                side()
                    .justify_end()
                    .children(tools.map(|tools| tools.mr(layout.space(2.5)))),
            )
    }

    pub(super) fn notices(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let row = |alert: Alert| {
            div()
                .flex_none()
                .px(theme.space(4.0))
                .pb(theme.space(2.0))
                .child(alert)
                .into_any_element()
        };
        let schedules_shown = self.page.account().is_none();
        let paused = (schedules_shown && schedules::paused(cx)).then(|| {
            let message = [
                Some("Open Scripts to fix this."),
                schedules::missed_runs(cx),
            ];
            let message = message.into_iter().flatten().collect::<Vec<_>>();
            Alert::new(
                "paused-schedules",
                Tone::Warning,
                "Schedules are paused because Mira can't open your saved script inputs",
            )
            .body(message.join(" "))
        });
        let unsaved = schedules::unsaved(cx)
            .map(|warning| Alert::new("unsaved-schedules", Tone::Danger, warning));
        let notice = self.notice.as_ref().map(|notice| {
            Alert::new("notice", Tone::Danger, notice.says(cx)).action(
                Button::icon("notice-dismiss", Icon::X, "Dismiss")
                    .size(Size::Small)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    })),
            )
        });
        [paused, unsaved, notice]
            .into_iter()
            .flatten()
            .map(row)
            .collect()
    }

    fn sidebar(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let typography = theme.typography;
        let waiting = fleet
            .accounts
            .values()
            .filter(|presence| presence.standing().needs_you())
            .count();
        let ink = theme.clone();
        let this = cx.weak_entity();
        let open_overview = move |_, _: &mut Window, cx: &mut App| {
            this.update(cx, |manager, cx| manager.open_scope(Scope::All, cx))
                .ok();
        };
        let overview = Tabs::new("overview", "Overview", 1, move |_| {
            let tab = Tab::new("Overview").start_slot(icon(Icon::House, ink.sidebar_foreground));
            if waiting == 0 {
                return tab;
            }
            tab.description(need_you(waiting))
                .end_slot(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .font_features(tabular())
                        .text_color(ink.warning)
                        .child(need_you(waiting)),
                )
                .child("Overview")
        })
        .page_sidebar()
        .small()
        .selected(if self.page.scope() == Scope::All {
            0
        } else {
            usize::MAX
        })
        .on_select(open_overview.clone())
        .on_activate(open_overview);
        let search = sidebar_action(theme, "open-search", Icon::Search, "Search", "⌘K")
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)));
        let add = sidebar_action(theme, "add-account", Icon::Plus, "Add account", "⇧⌘N")
            .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx)));
        let rows: Rc<[(SetupId, SharedString, SharedString)]> = fleet
            .setups
            .iter()
            .map(|view| {
                let scripts = view.summary.clone().unwrap_or_else(|| "No script".into());
                (view.setup.id(), view.setup.name.clone().into(), scripts)
            })
            .collect();
        let selected = match self.page.scope() {
            Scope::Setup(id) => rows.iter().position(|(row, ..)| *row == id),
            Scope::All => None,
        };
        let (this, choices) = (cx.weak_entity(), rows.clone());
        let open_setup = move |index: usize, _: &mut Window, cx: &mut App| {
            let id = choices[index].0;
            this.update(cx, |manager, cx| manager.open_scope(Scope::Setup(id), cx))
                .ok();
        };
        let this = cx.weak_entity();
        let quiet = theme.muted_foreground;
        let setups = Tabs::new("setups", "Setups", rows.len(), move |index| {
            let (id, name, scripts) = &rows[index];
            let (this, id) = (this.clone(), *id);
            Tab::new(name.clone())
                .description(scripts.clone())
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.clone()),
                )
                .detail(
                    div()
                        .text_caption(typography)
                        .text_color(quiet)
                        .truncate()
                        .child(scripts.clone()),
                )
                .menu(move |_, _| setup_menu(&this, id))
        })
        .page_sidebar()
        .small()
        .selected(selected.unwrap_or(usize::MAX))
        .on_select(open_setup.clone())
        .on_activate(open_setup);
        v_flex()
            .flex_none()
            .w(layout.sidebar)
            .min_h_0()
            .text_color(theme.sidebar_foreground)
            .child(div().flex_none().h(layout.chrome))
            .child(overview)
            .child(
                v_flex()
                    .flex_none()
                    .px(layout.space(2.0))
                    .gap(layout.space(1.0))
                    .child(search)
                    .child(add),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .pt(layout.space(3.0))
                    .pl(layout.space(4.0))
                    .pr(layout.space(2.5))
                    .text_caption(typography)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("Setups")
                    .child(
                        Button::icon("new-setup", Icon::Plus, "New setup")
                            .size(Size::Small)
                            .shortcut("⌘N")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_setup(Vec::new(), Vec::new(), window, cx)
                            })),
                    ),
            )
            .map(|sidebar| {
                if fleet.setups.is_empty() {
                    sidebar.child(
                        div()
                            .px(layout.space(4.0))
                            .text_caption(typography)
                            .text_color(theme.faint_foreground())
                            .child("A setup runs scripts on a group of accounts."),
                    )
                } else {
                    sidebar.child(
                        div()
                            .id("setups-list")
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(setups),
                    )
                }
            })
            .children(
                updates::button(Placement::new(Side::Right, Align::End), cx).map(|button| {
                    h_flex()
                        .flex_none()
                        .mt_auto()
                        .justify_end()
                        .p(layout.space(2.0))
                        .child(button)
                }),
            )
    }

    fn unreadable(&self, theme: &Theme, error: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let path = AccountsStore::read(cx).path().to_owned();
        v_flex()
            .flex_1()
            .min_w_0()
            .pb(theme.space(4.0))
            .child(div().flex_none().h(theme.layout.chrome))
            .children(self.notices(theme, cx))
            .child(
                div().flex().flex_1().items_center().justify_center().child(
                    Empty::new("Couldn't load your accounts", error)
                        .action(
                            Button::new("accounts-retry", "Try again")
                                .variant(Variant::Primary)
                                .on_click(cx.listener(|_, _, _, cx| AccountsStore::reload(cx))),
                        )
                        .action(
                            Button::new("accounts-show", "Show in Finder")
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn form(
        &self,
        theme: &Theme,
        form: &Form,
        fleet: &FleetSnapshot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = theme.layout;
        let scale = theme.typography.body / TEXT_BODY;
        let (username, password, other) = match form.error.clone() {
            Some(Problem::Username(message)) => (Some(message), None, None),
            Some(Problem::Password(message)) => (None, Some(message), None),
            Some(Problem::Other(message)) => (None, None, Some(message)),
            None => (None, None, None),
        };
        let current = form.server.clone();
        let restriction = current.as_deref().and_then(|name| {
            let server = ServerDirectory::fresh_servers(cx)
                .iter()
                .find(|server| server.name == name)?;
            server_limit(server).or(server.members.then_some("Members"))
        });
        let pick: PickServer = Rc::new(super::with(cx, |manager, server, cx| {
            if let Some(form) = &mut manager.form {
                form.server = server;
                cx.notify();
            }
        }));
        let server = DropdownMenu::new("account-server")
            .on_open(|_, cx| {
                if matches!(ServerDirectory::status(cx), ServerCheckStatus::Done(_)) {
                    ServerDirectory::refresh_if_stale(cx);
                }
            })
            .width((px(320.0) * scale).round())
            .align(Align::End)
            .max_height(px(268.0))
            .trigger(
                Button::new("account-server-trigger", "Server")
                    .combobox(current.clone().map(Into::into))
                    .w_full()
                    .font_weight(FontWeight::NORMAL)
                    .end_slot(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(Icon::ChevronDown),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(current.is_none(), |label| {
                                label.text_color(theme.muted_foreground)
                            })
                            .child(current.clone().unwrap_or_else(|| NO_SERVER.into())),
                    )
                    .children(restriction.map(|label| {
                        div()
                            .text_size(small(theme))
                            .text_color(theme.warning)
                            .child(label)
                    })),
            )
            .items(move |_, cx| {
                let status = ServerDirectory::status(cx);
                let servers = ServerDirectory::servers(cx);
                let mut items = Vec::new();
                if !servers.is_empty() || matches!(status, ServerCheckStatus::Done(_)) {
                    items = server_items(servers, Some(current.as_deref()), &pick, cx);
                    items.push(MenuItem::separator().pinned());
                }
                let footer = MenuItem::footer_action(
                    server_note(cx),
                    Icon::RefreshCw,
                    "Check again",
                    matches!(status, ServerCheckStatus::Running),
                    |_, cx| ServerDirectory::refresh(cx),
                )
                .disabled(!ServerDirectory::ready(cx));
                items.push(match status {
                    ServerCheckStatus::Failed(_) if servers.is_empty() => footer.danger(),
                    _ => footer,
                });
                items
            });
        let mode = settings::lite_tabs(cx).then(|| {
            let this = cx.weak_entity();
            let chosen = form.client_mode();
            let mode = ToggleGroup::new(
                "account-mode",
                "Tab mode",
                ClientMode::ALL.map(ClientMode::label),
                chosen as usize,
            )
            .full_width()
            .on_select(move |index, _, cx| {
                let _ = this.update(cx, |manager, cx| {
                    if let Some(form) = &mut manager.form {
                        form.mode = Some(ClientMode::ALL[index]);
                        cx.notify();
                    }
                });
            });
            let live = form
                .editing
                .as_ref()
                .and_then(|id| fleet.presence(id))
                .is_some_and(|presence| presence.live().is_some());
            let field = Field::new("Tab mode", mode);
            if live {
                field.description(format!(
                    "{}\nChanges apply when you reopen the tab.",
                    chosen.description()
                ))
            } else {
                field.description(chosen.description())
            }
        });
        let label_width = (px(88.0) * scale).round();
        let fields = [
            Field::new("Username", form.username.clone()).error(username),
            Field::new("Password", form.password.clone()).error(password),
            Field::new("Server", server),
        ];
        let body = v_flex()
            .gap(layout.space(3.5))
            .children(
                fields
                    .into_iter()
                    .chain(mode)
                    .map(|field| field.columns(label_width)),
            )
            .children(other.map(|error| problem(theme, "account-problem", error)));
        let (title, save) = match form.editing {
            Some(_) => ("Edit login", "Save"),
            None => ("Add account", "Add account"),
        };
        let hidden = redacted::on(cx);
        let reason = if hidden {
            Some("Turn off Redact first")
        } else {
            form.reason(cx)
        };
        let close = cx.listener(|this, _: &(), _, cx| this.close_form(cx));
        Dialog::new("account-form", form.open, title)
            .width((layout.overlay_max_width * scale).round())
            .body(if hidden { redacted::hidden(cx) } else { body })
            .action(
                Button::new("cancel", "Cancel")
                    .variant(Variant::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
            )
            .action(
                Button::new("save", save)
                    .variant(Variant::Primary)
                    .disabled(reason.is_some())
                    .when_some(reason, Button::tooltip)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .on_close(move |window, cx| close(&(), window, cx))
    }

    fn dialogs(
        &self,
        theme: &Theme,
        fleet: &Arc<FleetSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let search = self.search.dialog("search", |_| {
            self.search_dialog(theme, fleet, cx).into_any_element()
        });
        let run = self.run.dialog("run-script", |run| {
            self.run_dialog(theme, run, fleet, window, cx)
                .into_any_element()
        });
        let setup = self.setup_form.as_ref().map(|form| {
            self.setup_dialog(theme, form, window, cx)
                .into_any_element()
        });
        let account = self.form.as_ref().map(|form| {
            if !form.open {
                return Dialog::new("account-form", false, "").into_any_element();
            }
            self.form(theme, form, fleet, cx).into_any_element()
        });
        let confirm = self.confirm.dialog("confirm", |ask| {
            self.confirmation(ask, cx).into_any_element()
        });
        let moving = self.moving.dialog("server-mover", |moving| {
            self.server_mover(moving, fleet, cx).into_any_element()
        });
        [search, run, setup, account, confirm, moving]
            .into_iter()
            .flatten()
            .collect()
    }

    fn confirmation(&self, ask: &Ask, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dismiss = cx.listener(|this, _: &(), _, cx| this.dismiss(cx));
        let cancel = || {
            Button::new("confirm-cancel", "Cancel")
                .variant(Variant::Ghost)
                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))
                .into_any_element()
        };
        let confirmed = |id: &'static str, label: &'static str, variant: Variant| {
            Button::new(id, label)
                .variant(variant)
                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                .into_any_element()
        };
        let shown = |id: &AccountId, name: &str| {
            redacted::account_name(id, name.to_owned(), cx).to_string()
        };
        let replace = |names: &[String]| {
            let (sentence, label) = match names {
                [one] => (
                    format!("{one} is busy. Replace stops it and clears its waiting queue."),
                    "Replace script",
                ),
                many => (
                    format!(
                        "{} are busy. Replace stops them and clears their waiting queues.",
                        join_names(many)
                    ),
                    "Replace scripts",
                ),
            };
            let button = confirmed("confirm-replace", label, Variant::Primary);
            (sentence, button)
        };
        let (title, description, actions): (String, String, Vec<AnyElement>) = match ask {
            Ask::Start { setup, name, busy } => {
                let names: Vec<_> = busy.members().map(|(id, name)| shown(id, name)).collect();
                let (sentence, button) = replace(&names);
                let some_free = AccountsStore::read(cx)
                    .setup(*setup)
                    .is_some_and(|setup| setup.members.len() > names.len());
                let mut choices = vec![cancel()];
                if some_free {
                    let skip = Button::new("confirm-skip", "Skip busy")
                        .on_click(cx.listener(|this, _, _, cx| this.start_free(cx)));
                    choices.push(skip.into_any_element());
                }
                choices.push(button);
                (
                    format!("Start {}?", redacted::setup(*setup, name.clone(), cx)),
                    sentence,
                    choices,
                )
            }
            Ask::Run { script, agreed, .. } => {
                let busy = agreed
                    .conflicts
                    .iter()
                    .map(|conflict| shown(&conflict.account, &conflict.name));
                let (sentence, button) = replace(&busy.collect::<Vec<_>>());
                (
                    format!("Run {}?", script_catalog::name(script, cx)),
                    sentence,
                    vec![cancel(), button],
                )
            }
            Ask::Stop { prompt, .. } => (
                prompt.title(cx),
                prompt.description(cx),
                vec![
                    cancel(),
                    confirmed("confirm-stop", prompt.button(), Variant::Danger),
                ],
            ),
            Ask::Close {
                targets,
                running,
                launches,
                ..
            } => {
                let one = targets.len() == 1;
                let (title, description, button) = if *launches == targets.len() {
                    if one {
                        let name = redacted::account(&targets[0].account, cx);
                        (
                            format!("Cancel launch for {name}?"),
                            format!("{name} won't open."),
                            "Cancel launch",
                        )
                    } else {
                        (
                            format!("Cancel {launches} launches?"),
                            format!("{launches} accounts won't open."),
                            "Cancel launches",
                        )
                    }
                } else if *launches > 0 {
                    let stops = match *running {
                        0 => String::new(),
                        1 => "1 script stops. ".to_owned(),
                        count => format!("{count} scripts stop. "),
                    };
                    (
                        format!("Close {} accounts?", targets.len()),
                        format!("{stops}{} won't open.", plural(*launches, "account")),
                        "Close accounts",
                    )
                } else {
                    let title = match targets.as_slice() {
                        [one] => format!("Close {}?", redacted::account(&one.account, cx)),
                        many => format!("Close {} tabs?", many.len()),
                    };
                    (
                        title,
                        games_close(targets.len(), *running).into(),
                        if one { "Close tab" } else { "Close tabs" },
                    )
                };
                (
                    title,
                    description,
                    vec![
                        cancel(),
                        confirmed("confirm-close", button, Variant::Danger),
                    ],
                )
            }
            Ask::Remove { account } => {
                let id = account.id();
                let name = shown(&id, account.display_name());
                let setups = AccountsStore::read(cx)
                    .setups()
                    .iter()
                    .filter(|setup| setup.has(&id))
                    .count();
                let login = "This deletes the saved login and settings.";
                let description = match setups {
                    0 => login.into(),
                    count => format!(
                        "{login} The account will also be removed from {}.",
                        plural(count, "setup")
                    ),
                };
                (
                    format!("Remove {name}?"),
                    description,
                    vec![
                        cancel(),
                        confirmed("confirm-remove", "Remove account", Variant::Danger),
                    ],
                )
            }
            Ask::Skip {
                account,
                script,
                next,
                ..
            } => (
                format!("Skip {script} on {}?", redacted::account(account, cx)),
                match next {
                    Some(next) => capitalized(&format!("{script} stops and {next} starts.")),
                    None => "The script stops. Nothing else is queued.".into(),
                },
                vec![
                    cancel(),
                    confirmed("confirm-skip", "Skip script", Variant::Danger),
                ],
            ),
            Ask::Clear {
                account, waiting, ..
            } => (
                format!("Clear {}'s queue?", redacted::account(account, cx)),
                format!(
                    "{} the queue, and finished queue history is cleared too.",
                    match waiting {
                        1 => "1 waiting script leaves".to_owned(),
                        many => format!("{many} waiting scripts leave"),
                    }
                ),
                vec![
                    cancel(),
                    confirmed("confirm-clear", "Clear queue", Variant::Danger),
                ],
            ),
            Ask::Delete { setup, name, .. } => {
                let name = redacted::setup(*setup, name.clone(), cx);
                (
                    format!("Delete {name}?"),
                    format!("The accounts in {name} stay in Mira. Only the setup is deleted."),
                    vec![
                        cancel(),
                        confirmed("confirm-delete", "Delete setup", Variant::Danger),
                    ],
                )
            }
        };
        let four = actions.len() == 4;
        actions
            .into_iter()
            .fold(
                Dialog::new("confirm", true, title)
                    .alert()
                    .when(!description.is_empty(), |dialog| {
                        dialog.description(description)
                    })
                    .when(four, |dialog| dialog.width(FOUR_CHOICES)),
                |dialog, action| dialog.action(action),
            )
            .on_close(move |window, cx| dismiss(&(), window, cx))
    }
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.window(window, cx).into_any_element();
        let unsaved = crate::windows::settings::save_warning(cx);
        let taken = Self::taken_username(cx);
        if unsaved.is_none() && taken.is_none() {
            return content;
        }
        v_flex()
            .size_full()
            .window_surface(cx.theme())
            .child(div().flex_1().min_h_0().child(content))
            .children(unsaved)
            .children(taken)
            .into_any_element()
    }
}

impl Manager {
    fn taken_username(cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = account_settings::taken_username(cx)?;
        let account = AccountsStore::read(cx).account(&id)?;
        let name = redacted::account_name(&id, account.username.clone(), cx);
        let edit = Button::new("edit-taken-username", "Edit login")
            .size(Size::Small)
            .on_click(cx.listener(move |this, _, _, cx| {
                let account = AccountsStore::read(cx).account(&id).cloned();
                if account.is_some() {
                    this.edit(account.as_ref(), cx);
                }
            }));
        Some(
            div().flex_none().p(cx.theme().space(2.0)).child(
                Alert::new(
                    "taken-username",
                    Tone::Danger,
                    format!("Couldn't save settings for {name}"),
                )
                .body("This username already has settings. Choose another.")
                .action(
                    div()
                        .debug_selector(|| "edit-taken-username".into())
                        .child(edit),
                ),
            ),
        )
    }

    fn window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let fleet = self.drawn_fleet(cx);
        self.keep_clock(fleet.timed || self.shows_server_age(), cx);
        let store = AccountsStore::read(cx);
        let loaded = store.open_error().is_none();
        let content = match store.open_error() {
            Some(error) => self.unreadable(&theme, error.clone(), cx),
            None if store.accounts().is_empty() => self.no_accounts(&theme, window, cx),
            None => match self.page.account().cloned() {
                Some(id) => self.account_page(&theme, &id, &fleet, window, cx),
                None => self.overview(&theme, &fleet, window, cx),
            },
        };
        let open = loaded && settings::manager_sidebar(cx);
        let sidebar = open.then(|| self.sidebar(&theme, &fleet, cx));
        let lead = loaded.then(|| self.lead(&theme, window, cx));
        let dialogs = self.dialogs(&theme, &fleet, window, cx);
        h_flex()
            .relative()
            .items_stretch()
            .size_full()
            .window_text(&theme)
            .bg(theme.frame)
            .key_context(format!("{FOCUS_SCOPE} {}", super::CONTEXT).as_str())
            .id("manager")
            .role(Role::Group)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(Self::focus_search))
            .when(loaded && !self.dialog_open(), |root| {
                root.on_action(cx.listener(|this, _: &AddAccount, _, cx| this.edit(None, cx)))
                    .on_action(cx.listener(|this, _: &NewSetup, window, cx| {
                        this.new_setup(Vec::new(), Vec::new(), window, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &OpenSearch, window, cx| {
                            this.open_search(window, cx)
                        }),
                    )
                    .on_action(cx.listener(|this, _: &text_field::Find, window, cx| {
                        match this.log_search(cx) {
                            Some(search) => {
                                mira_ui::nav::request_reveal(cx);
                                text_field::Find::in_search(&search)(&text_field::Find, window, cx)
                            }
                            None => this.open_search(window, cx),
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &text_field::SelectAll, _, cx| this.select_shown(cx)),
                    )
            })
            .on_key_down(cx.listener(Self::key_down))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(
                drag_area()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(theme.layout.chrome),
            )
            .children(sidebar)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_stretch()
                    .overflow_hidden()
                    .bg(theme.background)
                    .when(open, |stage| {
                        stage
                            .rounded_tl(theme.radius.control)
                            .rounded_bl(theme.radius.control)
                    })
                    .child(content),
            )
            .children(lead)
            .children(
                self.dotnet
                    .as_ref()
                    .and_then(|notice| notice.layer(window, cx)),
            )
            .children(dialogs)
    }
}
