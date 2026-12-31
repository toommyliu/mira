use std::{collections::HashSet, path::PathBuf, rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    Theme, h_flex, nav,
    primitives::{
        Align, Button, Icon, Input, InputEvent, Popover, Scrollbar,
        button::{Size, Variant},
        icon, small_icon,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Ask, Manager, Scope, Topic,
    blocker::{Answering, Blocker, MissingInputs, Quick, SERVER_ROW, ServerList, server_of},
    input,
    overview::{can_launch, small},
    run::RunRequest,
    tab_of,
    view::{back_link, title},
    with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    fleet::{
        commands::{self, TabRefusal},
        view::FleetSnapshot,
    },
    scripting::DialogId,
    settings,
    tabs::{
        access::TabSummary,
        dialogs::DialogReply,
        jobs::ScriptPhase,
        presence::{Login, Presence, Standing},
        queue::QueuedJobId,
        registry::TabRegistry,
        script::QueuedJobSummary,
        setup::can_stop,
    },
    windows::{
        capitalized,
        glance::{ended, script_time, state},
        log_page::{ExportFailed, LogPage, panel_head},
        redacted,
        scripts::home_relative,
    },
};

const FACT_LINE: Pixels = px(20.0);
const SERVER_TRIGGER: Pixels = px(24.0);
const SERVER_MENU_ROWS: f32 = 11.0;
const QUEUE_ROW: Pixels = px(32.0);
const LOG_MIN: Pixels = px(240.0);
pub(super) const PICKER_WIDTH: Pixels = px(380.0);
const PATH_WIDTHS: [Pixels; 2] = [px(200.0), px(420.0)];
const EXPORT_FAILED: &str = "Couldn't save the log. Try again in a different folder.";

struct Rename {
    name: Entity<Input>,
    failed: bool,
    _events: [Subscription; 2],
}

pub(super) struct Detail {
    account: AccountId,
    rename_button: FocusHandle,
    rename: Option<Rename>,
    last_submitted_name: Option<gpui::EntityId>,
    log: Entity<LogPage>,
    scroll: ScrollHandle,
    answering: Option<Answering>,
    missing: Option<MissingInputs>,
    typed_in: Option<FocusHandle>,
    choosing_server: bool,
    servers: ScrollHandle,
    queue: FocusHandle,
    cursor: Option<QueuedJobId>,
    _export: Subscription,
    _registry: Subscription,
}

impl Detail {
    fn new(account: AccountId, cx: &mut Context<Manager>) -> Self {
        let log = cx.new(LogPage::panel);
        let export = cx.subscribe(&log, |this, _, _: &ExportFailed, cx| {
            this.refuse(EXPORT_FAILED, cx)
        });
        Self {
            account,
            rename_button: cx.focus_handle(),
            rename: None,
            last_submitted_name: None,
            log,
            scroll: ScrollHandle::new(),
            answering: None,
            missing: None,
            typed_in: None,
            choosing_server: false,
            servers: ScrollHandle::new(),
            queue: cx.focus_handle(),
            cursor: None,
            _export: export,
            _registry: cx.observe_global::<TabRegistry>(|_, cx| cx.notify()),
        }
    }

    fn next_prompt(&mut self) -> Option<(FocusHandle, Entity<Input>)> {
        let shown = self.answering.as_ref().filter(|shown| !shown.sent)?;
        self.typed_in.take().zip(shown.prompt.clone())
    }
}

fn waiting(tab: &TabSummary) -> &[QueuedJobSummary] {
    let first = tab.queue.len().saturating_sub(tab.status.script.waiting);
    &tab.queue[first..]
}

fn can_switch(tab: &TabSummary) -> bool {
    matches!(tab.status.login, Login::ChooseServer | Login::Online)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Launch,
    Show,
    LogIn,
    Run,
    Stop,
    Restart,
    Server,
    Close,
    CancelLaunch,
}

impl Action {
    const ALL: [Self; 9] = [
        Self::Launch,
        Self::Show,
        Self::LogIn,
        Self::Run,
        Self::Stop,
        Self::Restart,
        Self::Server,
        Self::Close,
        Self::CancelLaunch,
    ];

    pub(super) fn in_menu(id: &AccountId, fleet: &FleetSnapshot, cx: &App) -> Vec<Self> {
        let presence = fleet.presence(id).unwrap_or(&Presence::Closed(None));
        let tab = tab_of(fleet, id);
        Self::ALL
            .into_iter()
            .filter(|action| *action != Self::Server && action.applies(id, presence, tab, cx))
            .collect()
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Launch => "Launch",
            Self::Show => "Show tab",
            Self::LogIn => "Log in",
            Self::Run => "Run…",
            Self::Stop => "Stop",
            Self::Restart => "Restart",
            Self::Server => "Server…",
            Self::Close => "Close tab",
            Self::CancelLaunch => "Cancel launch",
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Self::Launch | Self::Show => Icon::AppWindow,
            Self::LogIn => Icon::LogIn,
            Self::Run => Icon::Play,
            Self::Stop => Icon::Square,
            Self::Restart => Icon::RotateCcw,
            Self::Server => Icon::Server,
            Self::Close | Self::CancelLaunch => Icon::X,
        }
    }

    pub(super) fn applies(
        self,
        id: &AccountId,
        presence: &Presence,
        tab: Option<&TabSummary>,
        cx: &App,
    ) -> bool {
        match self {
            Self::Launch => can_launch(Some(presence)),
            Self::Show | Self::Close => presence.live().is_some(),
            Self::CancelLaunch => presence.waiting_to_open(),
            Self::LogIn => tab.is_some_and(|tab| tab.controls.login),
            Self::Run => !presence.broken(),
            Self::Stop => !presence.waiting_to_open() && can_stop(id, presence, cx),
            Self::Restart => tab.is_some_and(|tab| tab.status.script.can_retry),
            Self::Server => tab.is_some_and(can_switch),
        }
    }

    fn offered_by(self, blocker: &Blocker) -> bool {
        match blocker.quick() {
            Quick::LogIn { .. } => self == Self::LogIn,
            Quick::Launch => self == Self::Launch,
            Quick::Close => self == Self::Close,
            Quick::Restart | Quick::RunAgain(_) => self == Self::Restart,
            _ => false,
        }
    }

    pub(super) fn run(
        self,
        manager: &mut Manager,
        account: Account,
        window: &mut Window,
        cx: &mut Context<Manager>,
    ) {
        match self {
            Self::Launch | Self::LogIn => manager.launch(vec![account], cx),
            Self::Show => manager.show_account(account, cx),
            Self::Run => manager.open_run(RunRequest::Account(account.id()), window, cx),
            Self::Stop => manager.stop(vec![account], HashSet::new(), cx),
            Self::Restart => manager.restart(vec![account], HashSet::new(), cx),
            Self::Server => manager.move_servers(vec![account.id()], HashSet::new(), cx),
            Self::Close => manager.close(vec![account], HashSet::new(), cx),
            Self::CancelLaunch => {
                if manager
                    .presences(cx)
                    .get(&account.id())
                    .is_some_and(Presence::waiting_to_open)
                {
                    manager.close(vec![account], HashSet::new(), cx);
                }
            }
        }
    }
}

struct Fact {
    label: &'static str,
    value: SharedString,
    note: Option<SharedString>,
    opens: Option<Opens>,
}

enum Opens {
    Path(PathBuf),
    Servers,
}

fn facts(presence: &Presence, switches: bool, now: Instant) -> Vec<Fact> {
    let plain = |label, value: &Option<SharedString>, note: Option<SharedString>| {
        Some(Fact {
            label,
            value: value.clone()?,
            note,
            opens: None,
        })
    };
    let script = presence.script_fact().map(|fact| {
        let closed = matches!(presence, Presence::Closed(_));
        let stopped =
            fact.shown.phase == ScriptPhase::Stopped && presence.standing() == Standing::Idle;
        let time = if closed || stopped {
            Some(ended(fact.shown).into())
        } else {
            fact.time.map(|time| script_time(time, now).into())
        };
        let detail = if closed {
            fact.shown
                .phase
                .failure()
                .and_then(|error| error.lines().next())
                .map(|line| capitalized(line).into())
        } else {
            fact.activity.cloned()
        };
        let note = match (time, detail) {
            (Some(time), Some(detail)) => Some(format!("{time} · {detail}").into()),
            (time, detail) => time.or(detail),
        };
        Fact {
            label: "Script",
            value: fact.name.clone(),
            note,
            opens: Some(Opens::Path(fact.shown.entry.clone())),
        }
    });
    if let Some(summary) = presence.live() {
        let place = summary.place.as_ref();
        let character = summary.character.as_ref();
        let level = character
            .and_then(|character| character.level)
            .map(|level| format!("level {level}").into());
        let server = place.and_then(|place| place.server.clone());
        let server = if switches {
            Some(Fact {
                label: "Server",
                value: server.unwrap_or_else(|| "Choose server".into()),
                note: None,
                opens: Some(Opens::Servers),
            })
        } else {
            plain("Server", &server, None)
        };
        return [
            server,
            place.and_then(|place| plain("Map", &place.area, place.cell.clone())),
            character.and_then(|character| plain("Class", &character.class, level)),
            script,
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    script.into_iter().collect()
}

fn script_name(theme: &Theme, name: SharedString, path: &std::path::Path) -> Popover {
    let shown = home_relative(path);
    let [least, most] = PATH_WIDTHS;
    let width = theme.typography.mono * (shown.chars().count() as f32 * 0.62) + theme.space(6.0);
    let (ink, quiet) = (theme.foreground, theme.foreground.opacity(0.5));
    let trigger = Button::new("script-path-trigger", name.clone())
        .variant(Variant::Ghost)
        .description("Shows the script's file")
        .flex_initial()
        .min_w_0()
        .h(FACT_LINE)
        .px(px(0.0))
        .text_size(small(theme))
        .font_weight(FontWeight::NORMAL)
        .child(
            div()
                .id("name")
                .min_w_0()
                .truncate()
                .border_b_1()
                .border_dashed()
                .border_color(quiet)
                .line_height(px(17.0))
                .hover(move |name| name.border_color(ink))
                .child(name.clone()),
        );
    Popover::new("script-path")
        .align(Align::Start)
        .width(width.clamp(least, most))
        .trigger(trigger)
        .content({
            let theme = theme.clone();
            move |_, _, _| {
                v_flex()
                    .gap(theme.space(1.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                    .child(
                        div()
                            .font_family(theme.mono_family.clone())
                            .text_size(theme.typography.mono)
                            .text_color(theme.muted_foreground)
                            .child(shown.clone()),
                    )
                    .into_any_element()
            }
        })
}

impl Manager {
    pub(super) fn sync_detail(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.page.account().cloned() else {
            self.detail = None;
            return;
        };
        let mut detail = self
            .detail
            .take()
            .filter(|detail| detail.account == id)
            .unwrap_or_else(|| Detail::new(id.clone(), cx));
        if redacted::on(cx) {
            detail.rename = None;
        }
        let fleet = self.fleet.read(cx).snapshot().clone();
        let tab = tab_of(&fleet, &id);
        let blocker = fleet
            .presence(&id)
            .and_then(|presence| Blocker::of(presence, tab));
        let name = AccountsStore::read(cx)
            .account(&id)
            .map(|account| redacted::account(account, cx));
        let log = tab
            .and_then(|tab| TabRegistry::find(tab.id.number(), cx))
            .map(|tab| tab.log);
        detail.log.update(cx, |page, cx| {
            page.export_as(name.unwrap_or_default());
            page.show(log, cx);
        });
        detail.answering = Answering::follow(detail.answering, blocker.as_ref(), cx);
        detail.missing = MissingInputs::follow(detail.missing, blocker.as_ref(), tab, cx);
        let choosing = matches!(blocker, Some(Blocker::ChooseServer { .. }));
        if choosing && !detail.choosing_server {
            self.check_stale_servers(cx);
        }
        detail.choosing_server = choosing;
        self.detail = Some(detail);
    }

    pub(super) fn reply(
        &mut self,
        tab: u64,
        dialog: DialogId,
        reply: DialogReply,
        cx: &mut Context<Self>,
    ) {
        let shown = self
            .detail
            .as_mut()
            .and_then(|detail| detail.answering.as_mut())
            .filter(|shown| shown.answers(tab, dialog));
        if shown.as_ref().is_some_and(|shown| shown.sent) {
            return;
        }
        let done = commands::reply_dialog(tab, dialog, reply, cx);
        if let Some(shown) = shown {
            shown.sent = done.is_ok();
        }
        self.command(done, cx);
    }

    pub(super) fn skip_now(&mut self, tab: u64, revision: u64, cx: &mut Context<Self>) {
        let done =
            commands::check_tab(tab, revision, cx).and_then(|_| commands::skip_current(tab, cx));
        self.command(done, cx);
    }

    pub(super) fn clear_now(&mut self, tab: u64, revision: u64, cx: &mut Context<Self>) {
        let done =
            commands::check_tab(tab, revision, cx).and_then(|_| commands::clear_queue(tab, cx));
        self.command(done, cx);
    }

    pub(super) fn answering(&self) -> Option<&Answering> {
        self.detail.as_ref()?.answering.as_ref()
    }

    pub(super) fn typed_in(&mut self, prompt: FocusHandle) {
        if let Some(detail) = &mut self.detail {
            detail.typed_in = Some(prompt);
        }
    }

    fn keep_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((answered, prompt)) = self.detail.as_mut().and_then(Detail::next_prompt) else {
            return;
        };
        if window
            .focused(cx)
            .is_none_or(|focus| focus == answered || focus == self.focus)
        {
            let prompt = prompt.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&prompt, cx));
        }
    }

    pub(super) fn log_search(&self, cx: &App) -> Option<Entity<Input>> {
        let detail = self.detail.as_ref()?;
        Some(detail.log.read(cx).search().clone())
    }

    pub(super) fn missing(&self) -> Option<&MissingInputs> {
        self.detail.as_ref()?.missing.as_ref()
    }

    pub(super) fn missing_mut(&mut self) -> Option<&mut MissingInputs> {
        self.detail.as_mut()?.missing.as_mut()
    }

    pub(super) fn read_missing_again(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            detail.missing = None;
        }
        self.sync_detail(cx);
        cx.notify();
    }

    fn with_queue(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&TabSummary, &mut Context<Self>) -> Option<Result<(), TabRefusal>>,
    ) {
        let Some(id) = self.page.account() else {
            return;
        };
        let fleet = self.fleet.read(cx).snapshot().clone();
        if let Some(done) = tab_of(&fleet, id).and_then(|tab| change(tab, cx)) {
            self.command(done, cx);
        }
    }

    fn move_job(&mut self, job: QueuedJobId, by: isize, cx: &mut Context<Self>) {
        self.with_queue(cx, |tab, cx| {
            let first = tab.queue.len() - waiting(tab).len();
            let at = tab.queue.iter().position(|queued| queued.id == job)?;
            let to = at.checked_add_signed(by)?;
            if !(first..tab.queue.len()).contains(&to) {
                return None;
            }
            let (number, revision) = (tab.id.number(), tab.controls.revision);
            let checked = commands::check_tab(number, revision, cx);
            Some(checked.and_then(|_| commands::move_queued(number, job, to, cx)))
        });
    }

    fn remove_job(&mut self, job: QueuedJobId, window: &mut Window, cx: &mut Context<Self>) {
        let mut next = None;
        self.with_queue(cx, |tab, cx| {
            let jobs = waiting(tab);
            let at = jobs.iter().position(|queued| queued.id == job)?;
            let beside = jobs.get(at + 1).or_else(|| jobs[..at].last());
            next = beside.map(|beside| beside.id);
            Some(commands::remove_queued(tab.id.number(), job, cx))
        });
        let focus = match &mut self.detail {
            Some(detail) if next.is_some() => {
                detail.cursor = next;
                detail.queue.clone()
            }
            _ => self.focus.clone(),
        };
        window.focus(&focus, cx);
    }

    fn toggle_queue(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.with_queue(cx, |tab, cx| {
            let number = tab.id.number();
            Some(if paused {
                commands::resume_queue(number, cx)
            } else {
                commands::pause_queue(number, cx)
            })
        });
    }

    fn queue_key(
        &mut self,
        event: &KeyDownEvent,
        on: Option<QueuedJobId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let by = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.shift || modifiers.function {
            return;
        }
        cx.stop_propagation();
        let Some(detail) = &mut self.detail else {
            return;
        };
        let from = on.or(detail.cursor);
        if modifiers.alt {
            if let Some(job) = from {
                self.move_job(job, by, cx);
            }
            return;
        }
        let fleet = self.fleet.read(cx).snapshot().clone();
        let Some(jobs) = tab_of(&fleet, &detail.account).map(waiting) else {
            return;
        };
        let last = jobs.len().saturating_sub(1);
        let at = from.and_then(|from| jobs.iter().position(|job| job.id == from));
        let to = match at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by > 0 => 0,
            None => last,
        };
        detail.cursor = jobs.get(to).map(|job| job.id);
        window.focus(&detail.queue, cx);
        cx.notify();
    }

    fn account_top(
        &self,
        theme: &Theme,
        account: Option<&Account>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let back = match self.setup(cx) {
            Some(setup) if self.page.scope() != Scope::All => {
                redacted::setup(setup.id(), setup.name.clone(), cx)
            }
            _ => "Overview".into(),
        };
        let crumb = back_link(theme, back, cx.listener(|this, _, _, cx| this.back(cx)))
            .h(theme.layout.control);
        let tools = account.map(|account| {
            let tool = |id: &'static str, glyph, label: &'static str| {
                Button::new(id, label)
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .text_size(small(theme))
                    .text_color(theme.muted_foreground)
                    .start_slot(icon(glyph, theme.muted_foreground).size(Size::Small.icon_size()))
            };
            let edited = account.clone();
            let edit = tool("edit-account", Icon::LoginKey, "Edit login")
                .on_click(cx.listener(move |this, _, _, cx| this.edit(Some(&edited), cx)));
            let ask = Ask::Remove {
                account: account.clone(),
            };
            let remove = tool("remove-account", Icon::Trash, "Remove account…")
                .child("Remove")
                .when_some(super::busy(&account.id(), cx), |button, reason| {
                    button.disabled(true).tooltip(reason)
                })
                .on_click(cx.listener(move |this, _, _, cx| this.ask(ask.clone(), cx)));
            h_flex()
                .flex_none()
                .occlude()
                .debug_selector(|| "account-tools".into())
                .h(theme.layout.control)
                .gap(theme.space(1.0))
                .child(edit)
                .child(remove)
        });
        if settings::manager_sidebar(cx) {
            self.pane_top(theme, cx)
                .justify_between()
                .pr(theme.space(2.5))
                .child(crumb)
                .children(tools)
        } else {
            self.search_line(theme, crumb, tools, window, cx)
        }
    }

    pub(super) fn rename_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(account) = AccountsStore::read(cx).account(&detail.account) else {
            return;
        };
        if redacted::on(cx) {
            return;
        }
        let username = account.username.clone();
        let name = input(
            account.display_name().to_owned(),
            |cx| Input::new("Display name", cx).title().placeholder(username),
            cx,
        );
        name.update(cx, |name, cx| {
            name.set_description(Some("Leave blank to show your username.".into()), cx);
            name.select_all(cx);
        });
        let focus = name.focus_handle(cx);
        let events = [
            cx.subscribe_in(&name, window, |this, _, event, window, cx| {
                if let InputEvent::Submitted = event {
                    this.save_name(cx);
                    if let Some(detail) = &this.detail {
                        window.focus(&detail.rename_button, cx);
                    }
                }
            }),
            cx.on_blur(&focus, window, |this, window, cx| {
                if window.is_window_active() {
                    this.finish_rename(cx);
                }
            }),
        ];
        detail.rename = Some(Rename {
            name,
            failed: false,
            _events: events,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(detail) = &mut self.detail
            && detail.rename.take().is_some()
        {
            window.focus(&detail.rename_button, cx);
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn finish_rename(&mut self, cx: &mut Context<Self>) {
        // A failed write needs an explicit retry. Clicking elsewhere must not repeat it.
        if let Some(rename) = self
            .detail
            .as_ref()
            .and_then(|detail| detail.rename.as_ref())
            && !rename.failed
        {
            self.save_name(cx);
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(mut rename) = detail.rename.take() else {
            return;
        };
        cx.notify();
        let Some(account) = AccountsStore::read(cx).account(&detail.account) else {
            return;
        };
        let name = rename.name.read(cx).text().trim();
        if redacted::on(cx)
            || name == account.display_name()
            || (name.is_empty() && account.custom_name.is_none())
        {
            return;
        }
        let name = name.to_owned();
        detail.last_submitted_name = Some(rename.name.entity_id());
        let manager = cx.weak_entity();
        let restore = move |this: &mut Self, cx: &mut Context<Self>| {
            if !redacted::on(cx)
                && !this.dialog_open()
                && let Some(detail) = &mut this.detail
                && detail.last_submitted_name == Some(rename.name.entity_id())
                && detail.rename.is_none()
            {
                rename.failed = true;
                rename
                    .name
                    .update(cx, |field, cx| field.set_invalid(true, cx));
                detail.rename = Some(rename);
                cx.notify();
            }
        };
        match AccountsStore::set_display_name(&detail.account, &name, cx) {
            Ok(()) => {
                AccountsStore::on_failure(cx, move |_, cx| {
                    let _ = manager.update(cx, restore);
                });
                self.settle(Topic::Edits);
            }
            Err(error) => {
                self.warn(Topic::Edits, error.to_string());
                restore(self, cx);
            }
        }
    }

    fn account_title(&self, theme: &Theme, account: &Account, cx: &Context<Self>) -> AnyElement {
        let name = redacted::account(account, cx);
        let label = title(theme, name.clone())
            .debug_selector(|| "account-name".into())
            .min_w_0()
            .truncate();
        let Some(detail) = self.detail.as_ref().filter(|_| !redacted::on(cx)) else {
            return label.into_any_element();
        };
        let inset = theme.space(1.5);
        if let Some(rename) = &detail.rename {
            let color = if rename.failed {
                theme.invalid_border()
            } else {
                theme.ring
            };
            return title(theme, rename.name.clone())
                .id("account-name-editor")
                .debug_selector(|| "account-name-editor".into())
                .relative()
                .flex()
                .items_center()
                .min_w_0()
                .h(theme.layout.control_sm)
                .line_height(theme.typography.body_line)
                .ml(-inset)
                .px(inset)
                .mr(theme.space(4.0))
                .rounded(theme.radius.small)
                .bg(theme.input_fill())
                .child(theme.outline(color, theme.radius.small, px(0.0), px(1.0)))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.finish_rename(cx)))
                .into_any_element();
        }
        Button::new("rename-account-button", "Change display name")
            .description(name)
            .tooltip("Change display name")
            .focus(detail.rename_button.clone())
            .variant(Variant::Ghost)
            .size(Size::Small)
            .ml(-inset)
            .px(inset)
            .flex_initial()
            .min_w_0()
            .child(label)
            .end_slot(icon(Icon::Pencil, theme.muted_foreground))
            .on_click(cx.listener(|this, _, window, cx| this.rename_account(window, cx)))
            .into_any_element()
    }

    fn account_head(
        &self,
        theme: &Theme,
        account: &Account,
        standing: Standing,
        facts: Vec<Fact>,
        switch: Option<&TabSummary>,
        cx: &Context<Self>,
    ) -> Div {
        let fact = |fact: Fact| {
            let value = match (&fact.opens, switch) {
                (Some(Opens::Path(path)), _) => {
                    script_name(theme, fact.value, path).into_any_element()
                }
                (Some(Opens::Servers), Some(tab)) => self
                    .server_menu(theme, fact.value, tab, cx)
                    .into_any_element(),
                _ => div()
                    .min_w_0()
                    .truncate()
                    .child(fact.value)
                    .into_any_element(),
            };
            h_flex()
                .h(FACT_LINE)
                .min_w_0()
                .gap(theme.space(2.0))
                .child(value)
                .children(fact.note.map(|note| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(note)
                }))
        };
        let column = || v_flex().gap(px(2.0));
        let labels = column()
            .flex_none()
            .whitespace_nowrap()
            .text_color(theme.muted_foreground)
            .children(
                facts
                    .iter()
                    .map(|fact| div().h(FACT_LINE).child(fact.label)),
            );
        let values = column()
            .flex_1()
            .min_w_0()
            .children(facts.into_iter().map(fact));
        v_flex()
            .flex_none()
            .px(theme.space(4.0))
            .child(
                h_flex()
                    .min_w_0()
                    .min_h(theme.layout.control)
                    .gap(theme.space(2.5))
                    .child(self.account_title(theme, account, cx))
                    .child(state(theme, standing).flex_none()),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(theme.space(3.0))
                    .text_size(small(theme))
                    .line_height(FACT_LINE)
                    .font_features(tabular())
                    .child(labels)
                    .child(values),
            )
    }

    fn server_menu(
        &self,
        theme: &Theme,
        value: SharedString,
        tab: &TabSummary,
        cx: &Context<Self>,
    ) -> Popover {
        let number = tab.id.number();
        let here = server_of(tab);
        let label = here
            .as_ref()
            .map_or_else(|| value.clone(), |here| format!("Server: {here}").into());
        let trigger = Button::new("server-menu-trigger", label)
            .variant(Variant::Ghost)
            .flex_initial()
            .min_w_0()
            .h(SERVER_TRIGGER)
            .mx(-theme.space(1.5))
            .px(theme.space(1.5))
            .text_size(small(theme))
            .font_weight(FontWeight::NORMAL)
            .child(div().min_w_0().truncate().child(value))
            .end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground));
        let scroll = self.detail.as_ref().map(|detail| detail.servers.clone());
        let scroll = scroll.unwrap_or_default();
        let opened = with(cx, |this, open: bool, cx| {
            if open {
                if let Some(detail) = &this.detail {
                    detail.servers.set_offset(Default::default());
                }
                this.check_stale_servers(cx)
            }
        });
        let connect = Rc::new(with(cx, move |this, server, cx| {
            this.connect(number, server, cx)
        }));
        let inset = theme.space(1.5);
        let focus_ring = px(2.0);
        let row_padding = theme.space(2.5);
        Popover::new(("server-menu", number))
            .align(Align::Start)
            .width(PICKER_WIDTH)
            .max_height(SERVER_ROW * SERVER_MENU_ROWS + inset * 2.0)
            .inset(inset - focus_ring)
            .trigger(trigger)
            .on_open_change(opened)
            .content(move |close, _, _| {
                let (close, connect) = (close.clone(), connect.clone());
                let choose = move |server, window: &mut Window, cx: &mut App| {
                    close.close(window, cx);
                    connect(server, window, cx);
                };
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(
                        div()
                            .id("server-menu-scroll")
                            .min_h_0()
                            .overflow_y_scroll()
                            .scrollbar_width(Scrollbar::GUTTER)
                            .track_scroll(&scroll)
                            .px(row_padding + focus_ring)
                            .py(focus_ring)
                            .child(nav::pane_start(scroll.clone()))
                            .child(ServerList::new("switch", vec![here.clone()], choose))
                            .child(nav::pane_end()),
                    )
                    .child(Scrollbar::new("server-menu-scrollbar", scroll.clone()))
                    .into_any_element()
            })
    }

    fn account_actions(
        &self,
        theme: &Theme,
        account: &Account,
        presence: &Presence,
        tab: Option<&TabSummary>,
        blocker: Option<&Blocker>,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = account.id();
        let shown = Action::ALL.into_iter().filter(|action| {
            *action != Action::Server
                && action.applies(&id, presence, tab, cx)
                && !blocker.is_some_and(|blocker| action.offered_by(blocker))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap(theme.space(1.5))
            .px(theme.space(4.0))
            .pt(theme.space(3.0))
            .children(shown.map(|action| {
                let account = account.clone();
                Button::new(action.label(), action.label())
                    .variant(Variant::Outline)
                    .start_slot(icon(action.icon(), theme.foreground).size(px(14.0)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() == 1 {
                            action.run(this, account.clone(), window, cx)
                        }
                    }))
            }))
    }

    fn queue_section(
        &self,
        theme: &Theme,
        account: &Account,
        tab: &TabSummary,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let detail = self.detail.as_ref()?;
        let jobs = waiting(tab);
        let editable = !matches!(tab.status.login, Login::Broken(_));
        let can_toggle = editable && (tab.queue_paused || tab.can_pause_queue());
        let can_skip = editable && tab.status.script.can_skip;
        if jobs.is_empty() && !can_toggle && !can_skip {
            return None;
        }
        let (number, revision) = (tab.id.number(), tab.controls.revision);
        let paused = tab.queue_paused;
        let tool = |id: &'static str, icon: Icon, label: &'static str| {
            Button::icon(id, icon, label).size(Size::Small)
        };
        let skip = Ask::Skip {
            tab: number,
            revision,
            account: account.clone(),
            script: tab
                .status
                .name
                .as_ref()
                .map_or_else(|| "the current script".into(), ToString::to_string),
            next: jobs.first().map(|next| next.script_name.to_string()),
        };
        let clear = Ask::Clear {
            tab: number,
            revision,
            account: account.clone(),
            waiting: jobs.len(),
        };
        let (glyph, label) = if paused {
            (Icon::Play, "Resume")
        } else {
            (Icon::Pause, "Pause")
        };
        let title = if jobs.is_empty() { "Queue" } else { "Up next" };
        let head = panel_head(theme, title)
            .when(paused, |head| {
                head.child(
                    div()
                        .text_size(small(theme))
                        .text_color(theme.muted_foreground)
                        .child("Paused"),
                )
            })
            .child(div().flex_1())
            .child(
                h_flex()
                    .debug_selector(|| "queue-tools".into())
                    .gap(theme.space(1.0))
                    .child(
                        tool("queue-skip", Icon::SkipForward, "Skip")
                            .disabled(!can_skip)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.ask(skip.clone(), cx)),
                            ),
                    )
                    .child(
                        tool("queue-toggle", glyph, label)
                            .disabled(!can_toggle)
                            .when(paused, |toggle| toggle.variant(Variant::Secondary))
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                if event.click_count() == 1 {
                                    this.toggle_queue(paused, cx)
                                }
                            })),
                    )
                    .when(!jobs.is_empty(), |tools| {
                        tools.child(
                            tool("queue-clear", Icon::ListX, "Clear")
                                .disabled(!editable)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.ask(clear.clone(), cx)),
                                ),
                        )
                    }),
            );
        if jobs.is_empty() {
            return Some(head.into_any_element());
        }
        let keyed = detail.queue.is_focused(window) && nav::keyboard_input(window, cx);
        let last = jobs.len() - 1;
        let rows = jobs.iter().enumerate().map(|(at, job)| {
            let ringed = keyed && detail.cursor == Some(job.id);
            Self::queue_row(theme, job, at, last, ringed, editable, cx)
        });
        let rows: Vec<_> = rows.collect();
        let list = v_flex()
            .id("queue-list")
            .role(Role::List)
            .aria_label("Up next")
            .px(theme.space(1.5))
            .when(editable, |list| {
                list.track_focus(&detail.queue.clone().tab_stop(true))
                    .on_key_down(cx.listener(|this, event, window, cx| {
                        this.queue_key(event, None, window, cx)
                    }))
            })
            .children(rows);
        Some(
            v_flex()
                .flex_none()
                .child(head)
                .child(list)
                .into_any_element(),
        )
    }

    fn queue_row(
        theme: &Theme,
        job: &QueuedJobSummary,
        at: usize,
        last: usize,
        ringed: bool,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = job.id;
        let name = &job.script_name;
        let group = SharedString::from(format!("queued-{id:?}"));
        let tool = |action: &str, icon: Icon, label: String, tip: &'static str| {
            Button::icon(SharedString::from(format!("{action}-{id:?}")), icon, label)
                .tooltip(tip)
                .size(Size::Small)
        };
        let selector = name.clone();
        let row = h_flex()
            .id(group.clone())
            .debug_selector(move || format!("queued-{selector}"))
            .role(Role::ListItem)
            .aria_label(name.clone())
            .aria_position_in_set(at + 1)
            .aria_size_of_set(last + 1)
            .relative()
            .h(QUEUE_ROW)
            .gap(theme.space(2.0))
            .pl(theme.space(2.5))
            .pr(theme.space(1.0))
            .rounded(theme.radius.small)
            .child(
                div()
                    .flex_none()
                    .min_w(px(14.0))
                    .text_size(small(theme))
                    .font_features(tabular())
                    .text_color(theme.muted_foreground)
                    .child((at + 1).to_string()),
            )
            .child(div().flex_1().min_w_0().truncate().child(name.clone()));
        if !editable {
            return row;
        }
        row.hover(|row| row.bg(theme.ghost_hover()))
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.queue_key(event, Some(id), window, cx)
            }))
            .child(
                h_flex()
                    .flex_none()
                    .gap(theme.space(1.0))
                    .when(last > 0, |tools| {
                        tools
                            .child(
                                tool("up", Icon::ChevronUp, format!("Move {name} up"), "Move up")
                                    .shortcut("⌥↑")
                                    .disabled(at == 0)
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.move_job(id, -1, cx)
                                        }),
                                    ),
                            )
                            .child(
                                tool(
                                    "down",
                                    Icon::ChevronDown,
                                    format!("Move {name} down"),
                                    "Move down",
                                )
                                .shortcut("⌥↓")
                                .disabled(at == last)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.move_job(id, 1, cx)),
                                ),
                            )
                    })
                    .child(
                        tool(
                            "remove",
                            Icon::Trash,
                            format!("Remove {name} from the queue"),
                            "Remove",
                        )
                        .on_click(cx.listener(
                            move |this, event: &ClickEvent, window, cx| {
                                if event.click_count() == 1 {
                                    this.remove_job(id, window, cx)
                                }
                            },
                        )),
                    ),
            )
            .when(ringed, |row| {
                row.child(theme.ring_around(theme.ring, theme.radius.small, px(0.0)))
            })
    }

    pub(super) fn account_page(
        &mut self,
        theme: &Theme,
        id: &AccountId,
        fleet: &FleetSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.keep_typing(window, cx);
        let page = v_flex().relative().flex_1().min_w_0().min_h_0();
        let account = AccountsStore::read(cx).account(id).cloned();
        let top = self.account_top(theme, account.as_ref(), window, cx);
        let page = page.child(top).children(self.notices(theme, cx));
        let Some(account) = account else {
            return page.into_any_element();
        };
        let closed = Presence::Closed(None);
        let presence = fleet.presence(id).unwrap_or(&closed);
        let tab = tab_of(fleet, id);
        let blocker = Blocker::of(presence, tab);
        let now = Instant::now();
        let choosing = matches!(blocker, Some(Blocker::ChooseServer { .. }));
        let switch = tab.filter(|tab| can_switch(tab) && !choosing);
        let facts = facts(presence, switch.is_some(), now);
        let head = self.account_head(theme, &account, presence.standing(), facts, switch, cx);
        let actions = self.account_actions(theme, &account, presence, tab, blocker.as_ref(), cx);
        let divided = || div().flex_none().border_t_1().border_color(theme.border);
        let blocked = blocker.map(|blocker| {
            divided().child(self.blocker_section(theme, &account, &blocker, tab, cx))
        });
        let queue = tab
            .and_then(|tab| self.queue_section(theme, &account, tab, window, cx))
            .map(|queue| divided().pb(theme.space(4.0)).child(queue));
        let Some(detail) = &self.detail else {
            return page.child(head).child(actions).into_any_element();
        };
        nav::set_scroll_root(&detail.scroll, window, cx);
        let log = divided()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(LOG_MIN)
            .child(detail.log.clone());
        page.child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("account-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&detail.scroll)
                        .child(
                            v_flex()
                                .min_h_full()
                                .child(head)
                                .child(actions.pb(theme.space(4.0)))
                                .children(blocked)
                                .children(queue)
                                .child(log),
                        ),
                )
                .child(Scrollbar::new("account-scrollbar", detail.scroll.clone())),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::tabs::presence::{Place, ScriptState, Summary};

    fn listed(presence: &Presence) -> Vec<(&'static str, String, Option<String>)> {
        let now = Instant::now();
        facts(presence, false, now)
            .into_iter()
            .map(|fact| {
                let note = fact.note.map(|note| note.to_string());
                (fact.label, fact.value.to_string(), note)
            })
            .collect()
    }

    #[test]
    fn the_server_shows_only_while_the_account_is_in_the_game() {
        let logging_in = Summary::test(Login::LoggingIn { attempt: 1, of: 3 }, None);
        let playing = Summary {
            place: Some(Place {
                server: Some("Artix".into()),
                area: None,
                cell: None,
            }),
            ..Summary::test(Login::Online, None)
        };
        assert_eq!(listed(&Presence::Closed(None)), []);
        assert_eq!(listed(&Presence::Open(logging_in)), []);
        assert_eq!(
            listed(&Presence::Open(playing)),
            [("Server", "Artix".to_owned(), None)]
        );
    }

    #[test]
    fn an_open_account_says_when_its_script_ended_and_names_only_a_stop() {
        let at = Instant::now() - Duration::from_secs(20 * 60);
        let failed = ScriptPhase::Failed("bank is full".into());
        for (phase, note) in [
            (ScriptPhase::Running, "20m"),
            (ScriptPhase::Stopping, "20m"),
            (ScriptPhase::Finished, "20m ago"),
            (failed, "20m ago"),
            (ScriptPhase::Stopped, "stopped 20m ago"),
        ] {
            let script = ScriptState::test("/s/daily.ts", phase, Some(at));
            let open = Presence::Open(Summary::test(Login::Online, Some(script)));
            let (.., shown) = listed(&open).pop().unwrap();
            assert_eq!(shown.as_deref(), Some(note));
        }
    }

    #[test]
    fn a_closed_account_says_how_its_last_script_ended_and_why() {
        let ended = Instant::now() - Duration::from_secs(20 * 60);
        let cases = [
            (ScriptPhase::Finished, "finished 20m ago"),
            (
                ScriptPhase::Failed("bank is full\n  at farm (daily.ts:3)".into()),
                "failed 20m ago · Bank is full",
            ),
        ];
        for (phase, note) in cases {
            let last = ScriptState::test("/s/daily.ts", phase, Some(ended));
            let facts = listed(&Presence::Closed(Some(last)));
            assert_eq!(
                facts,
                [("Script", "daily.ts".to_owned(), Some(note.to_owned()))]
            );
        }
    }
}
