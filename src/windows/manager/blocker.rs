use std::{collections::HashSet, path::PathBuf, rc::Rc};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, NoAction,
    ParentElement as _, Pixels, RenderOnce, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, Theme, h_flex,
    nav::{self, Axis, Step},
    primitives::{
        Button, Icon, Input, Scrollbar,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{
    INPUTS_UNREADABLE, Manager, dotnet_refusal,
    overview::small,
    run::fitting,
    schedule::{loading, note, problem as problem_note},
    server_note,
    view::{members_only, server_load, server_players},
    with,
};
use crate::{
    accounts::{Account, AccountsStore},
    automation::auto_relogin::Relogin,
    fleet::{
        commands::{
            self, RunInputs, RunMode, ScriptInputsSnapshot, ScriptRef, ScriptTarget,
            ServerSelection, ServerSelectionError, TabRefusal,
        },
        servers::{ServerCheckStatus, ServerDirectory},
    },
    net::Server,
    script_inputs::{self, Declared, Definition, Meta, Values},
    scripting::{DialogId, DialogRequest},
    tabs::{
        access::TabSummary,
        dialogs::{ActiveDialog, DialogReply},
        presence::{Presence, Problem},
        queue::QueuedJobId,
    },
    windows::{
        capitalized,
        inputs_form::{self, FormState, InputsForm, ScriptFile, Submitted},
        script_form,
    },
};

pub(super) enum Blocker<'a> {
    Dialog { tab: u64, dialog: &'a ActiveDialog },
    Account(Problem<'a>),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Asking {
    tab: u64,
    job: QueuedJobId,
    script: PathBuf,
}

impl Asking {
    fn of(tab: &TabSummary) -> Option<Self> {
        Some(Self {
            tab: tab.id.number(),
            job: tab.input_job?,
            script: tab.status.script.shown.as_ref()?.entry.clone(),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Quick {
    Continue,
    Confirm {
        cancel: SharedString,
        accept: SharedString,
    },
    Pick(Vec<SharedString>),
    Open(&'static str),
    LogIn {
        edit: bool,
    },
    Launch,
    Close,
    Restart,
    RunAgain(PathBuf),
}

const QUICK_CHOICES: usize = 2;
const FORM_WIDTH: Pixels = px(420.0);
pub(super) const SERVER_ROW: Pixels = px(32.0);
pub(super) const SERVER_STATUS: Pixels = px(36.0);
pub(super) const FOCUS_RING: Pixels = px(2.0);
const ERROR_LINES: usize = 4;
const PROMPT: &str = "ManagerPrompt";

pub(super) fn bind_keys(cx: &mut App) {
    let input = format!("{PROMPT} > Input");
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some(&input))]);
}

impl<'a> Blocker<'a> {
    pub(super) fn of(presence: &'a Presence, tab: Option<&'a TabSummary>) -> Option<Self> {
        let problem = presence.problem()?;
        if matches!(presence, Presence::Open(_))
            && let Some(tab) = tab
            && let Some(dialog) = &tab.active_dialog
        {
            return Some(Self::Dialog {
                tab: tab.id.number(),
                dialog,
            });
        }
        if tab.is_none() && matches!(problem, Problem::ChooseServer | Problem::MissingInput) {
            return None;
        }
        Some(Self::Account(problem))
    }

    pub(super) fn heading(&self, script: Option<&SharedString>) -> SharedString {
        match self {
            Self::Dialog { .. } => match script {
                Some(script) => format!("{script} is waiting for you").into(),
                None => "The script is waiting for you".into(),
            },
            Self::Account(problem) => problem.label().into(),
        }
    }

    pub(super) fn message(&self) -> Option<SharedString> {
        let Self::Account(problem) = self else {
            return None;
        };
        match problem {
            Problem::LoginFailed(error)
            | Problem::GameFailed(error)
            | Problem::OpenFailed(error)
            | Problem::ScriptError { error, .. } => Some(capitalized(error).into()),
            Problem::Disconnected(Relogin::GaveUp(_)) => Some("Auto-relogin gave up".into()),
            Problem::Disconnected(Relogin::Off) => Some("Auto relogin is off".into()),
            Problem::MissingInput
            | Problem::ChooseServer
            | Problem::Disconnected(Relogin::On)
            | Problem::LoggedOut => None,
        }
    }

    pub(super) fn dialog(&self) -> Option<(u64, DialogId)> {
        match self {
            Self::Dialog { tab, dialog } => Some((*tab, dialog.reply_id)),
            _ => None,
        }
    }

    pub(super) fn quick(&self) -> Quick {
        match self {
            Self::Dialog { dialog, .. } => match &dialog.request {
                DialogRequest::Alert { .. } => Quick::Continue,
                DialogRequest::Confirm {
                    confirm, cancel, ..
                } => Quick::Confirm {
                    cancel: label(cancel.as_deref(), "Cancel"),
                    accept: label(confirm.as_deref(), "Confirm"),
                },
                DialogRequest::Choose { choices, .. } if choices.len() <= QUICK_CHOICES => {
                    Quick::Pick(choices.iter().cloned().map(Into::into).collect())
                }
                DialogRequest::Choose { .. } | DialogRequest::Prompt { .. } => {
                    Quick::Open("Answer…")
                }
            },
            Self::Account(problem) => match problem {
                Problem::MissingInput => Quick::Open("Set inputs…"),
                Problem::ChooseServer => Quick::Open("Choose…"),
                Problem::LoginFailed(_) => Quick::LogIn { edit: true },
                Problem::Disconnected(_) | Problem::LoggedOut => Quick::LogIn { edit: false },
                Problem::GameFailed(_) => Quick::Close,
                Problem::OpenFailed(_) => Quick::Launch,
                Problem::ScriptError { restarts: true, .. } => Quick::Restart,
                Problem::ScriptError { script, .. } => Quick::RunAgain(script.to_path_buf()),
            },
        }
    }
}

pub(super) struct Answering {
    tab: u64,
    dialog: DialogId,
    pub(super) prompt: Option<Entity<Input>>,
    pub(super) sent: bool,
}

impl Answering {
    pub(super) fn follow(
        shown: Option<Self>,
        blocker: Option<&Blocker>,
        cx: &mut App,
    ) -> Option<Self> {
        let Some(Blocker::Dialog { tab, dialog }) = blocker else {
            return None;
        };
        if let Some(shown) = shown.filter(|shown| shown.answers(*tab, dialog.reply_id)) {
            return Some(shown);
        }
        let prompt = match &dialog.request {
            DialogRequest::Prompt {
                message,
                default,
                placeholder,
                ..
            } => Some(cx.new(|cx| {
                let mut input = Input::new(message.clone(), cx)
                    .placeholder(placeholder.clone().unwrap_or_default());
                if let Some(default) = default {
                    input.set_text(default.clone(), cx);
                }
                input
            })),
            _ => None,
        };
        Some(Self {
            tab: *tab,
            dialog: dialog.reply_id,
            prompt,
            sent: false,
        })
    }

    pub(super) fn answers(&self, tab: u64, dialog: DialogId) -> bool {
        self.tab == tab && self.dialog == dialog
    }
}

pub(super) struct MissingInputs {
    asking: Asking,
    state: MissingState,
}

enum MissingState {
    Loading {
        _read: Task<()>,
    },
    Ready {
        form: Entity<InputsForm>,
        definition: Definition,
        defaults: Values,
        sending: bool,
        _changes: [Subscription; 2],
    },
    Unread(SharedString),
}

impl MissingInputs {
    pub(super) fn follow(
        shown: Option<Self>,
        blocker: Option<&Blocker>,
        tab: Option<&TabSummary>,
        cx: &mut Context<Manager>,
    ) -> Option<Self> {
        let asking = tab.and_then(Asking::of)?;
        if let Some(shown) = shown.filter(|shown| shown.asking == asking) {
            return Some(shown);
        }
        if !matches!(blocker, Some(Blocker::Account(Problem::MissingInput))) {
            return None;
        }
        Some(Self {
            state: MissingState::Loading {
                _read: read_missing(asking.clone(), cx),
            },
            asking,
        })
    }
}

fn read_missing(asked: Asking, cx: &mut Context<Manager>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let read = commands::inspect_script_inputs(asked.script.clone(), cx).await;
        let _ = this.update(cx, |this, cx| this.inputs_read(&asked, read, cx));
    })
}

fn missing_fields(
    definition: Definition,
    current: &Values,
    defaults: &Values,
) -> (Definition, Values) {
    let mut start = Values::new();
    let mut missing = Vec::new();
    for field in definition.fields() {
        let saved = current
            .get(&field.key)
            .filter(|value| field.check(value).is_ok());
        match saved.or_else(|| defaults.get(&field.key)) {
            Some(value) => {
                start.insert(field.key.clone(), value.clone());
            }
            None => missing.push(field.clone()),
        }
    }
    let shown = if missing.is_empty() {
        definition
    } else {
        Definition::new(missing)
    };
    (shown, start)
}

pub(super) fn problem(form: &InputsForm) -> Option<SharedString> {
    let FormState::Fields {
        definition, drafts, ..
    } = &form.state
    else {
        return None;
    };
    definition
        .fields()
        .iter()
        .zip(drafts)
        .find_map(|(field, draft)| script_form::error(field, draft))
}

type Choose = Rc<dyn Fn(String, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct ServerList {
    id: &'static str,
    here: Vec<Option<SharedString>>,
    scroll: Option<ScrollHandle>,
    choose: Choose,
}

impl ServerList {
    pub(super) fn new(
        id: &'static str,
        here: Vec<Option<SharedString>>,
        choose: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            here,
            scroll: None,
            choose: Rc::new(choose),
        }
    }

    pub(super) fn scroll(mut self, scroll: ScrollHandle) -> Self {
        self.scroll = Some(scroll);
        self
    }

    fn empty(&self, theme: &Theme, focus: FocusHandle, cx: &App) -> Div {
        let status = ServerDirectory::status(cx);
        let said = match status {
            ServerCheckStatus::Idle | ServerCheckStatus::Running => {
                return loading(theme, self.id, "Checking servers…")
                    .track_focus(&focus.tab_stop(true));
            }
            ServerCheckStatus::Failed(_) => problem_note(theme, self.id, server_note(cx)),
            ServerCheckStatus::Done(_) => note(theme, self.id, "No servers found"),
        };
        h_flex()
            .gap(theme.space(1.5))
            .child(said.min_w_0().text_size(small(theme)))
            .child(
                Button::new((self.id, 1_usize), "Check again")
                    .flex_none()
                    .focus(focus.clone())
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .disabled(!ServerDirectory::ready(cx))
                    .on_click(move |_, window, cx| {
                        window.focus(&focus, cx);
                        ServerDirectory::refresh(cx)
                    }),
            )
    }

    fn status(&self, theme: &Theme, recheck: FocusHandle, cx: &App) -> Div {
        let status = ServerDirectory::status(cx);
        let checking = matches!(status, ServerCheckStatus::Running);
        h_flex()
            .flex_none()
            .justify_between()
            .gap(theme.space(1.5))
            .min_h(SERVER_STATUS)
            .py(theme.space(0.75))
            .border_color(theme.border.opacity(0.5))
            .child(note(theme, self.id, server_note(cx)).min_w_0())
            .child(
                Button::icon((self.id, 1_usize), Icon::RefreshCw, "Check again")
                    .flex_none()
                    .focus(recheck)
                    .mr(-(theme.layout.control_sm - Size::Medium.icon_size()) / 2.0)
                    .size(Size::Small)
                    .busy(checking)
                    .disabled(!checking && !ServerDirectory::ready(cx))
                    .on_click(|_, _, cx| ServerDirectory::refresh(cx)),
            )
    }

    fn on(&self, server: &Server) -> usize {
        let on = |here: &&SharedString| here.eq_ignore_ascii_case(&server.name);
        self.here.iter().flatten().filter(on).count()
    }

    fn offers(&self, server: &Server) -> bool {
        server.online && self.on(server) < self.here.len()
    }

    fn row(&self, theme: &Theme, server: &Server, focus: &FocusHandle) -> Button {
        let here: Option<SharedString> = match self.on(server) {
            0 => None,
            on if on == self.here.len() => Some("Current".into()),
            on => Some(format!("{on} here").into()),
        };
        let ping = server.ping.map(|ping| format!("{} ms", ping.as_millis()));
        let described = [
            Some(server_players(server)),
            server.members.then(|| "Members".into()),
            here.clone(),
            ping.map(SharedString::from),
        ];
        let note = |text: SharedString| {
            div()
                .flex_none()
                .text_size(small(theme))
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let (choose, name) = (self.choose.clone(), server.name.clone());
        Button::new(
            SharedString::from(format!("{}-{}", self.id, server.name)),
            server.name.clone(),
        )
        .variant(Variant::Ghost)
        .description(
            described
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", "),
        )
        .focus(focus.clone())
        .disabled(!self.offers(server))
        .w_full()
        .h(SERVER_ROW)
        .px(theme.space(2.5))
        .on_click(move |event, window, cx| {
            if event.click_count() == 1 {
                choose(name.clone(), window, cx);
            }
        })
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(theme.space(2.5))
                .child(div().min_w_0().truncate().child(server.name.clone()))
                .children(server.members.then(|| members_only(theme)))
                .children(here.map(note))
                .child(div().flex_1())
                .child(server_load(server, theme).font_weight(FontWeight::NORMAL)),
        )
    }
}

impl RenderOnce for ServerList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let ids: Vec<String> = ServerDirectory::servers(cx)
            .iter()
            .map(|server| format!("{}-focus-{}", self.id, server.name))
            .collect();
        let focuses: Vec<FocusHandle> = ids
            .into_iter()
            .map(|id| nav::focus_handle(SharedString::from(id), window, cx))
            .collect();
        let [list, arrival, recheck] = ["list", "arrival", "recheck"].map(|part| {
            nav::focus_handle(
                SharedString::from(format!("{}-{part}", self.id)),
                window,
                cx,
            )
        });
        let arriving = arrival.is_focused(window);
        let servers = ServerDirectory::servers(cx);
        let offered: Vec<bool> = servers.iter().map(|server| self.offers(server)).collect();
        let first = offered.iter().position(|offered| *offered);
        let rows: Vec<Button> = servers
            .iter()
            .zip(&focuses)
            .map(|(server, focus)| self.row(&theme, server, focus))
            .collect();
        let (empty, status) = if servers.is_empty() {
            let held = recheck.is_focused(window);
            let focus = if held { recheck } else { arrival };
            (Some(self.empty(&theme, focus, cx)), None)
        } else {
            (None, Some(self.status(&theme, recheck, cx)))
        };
        if let Some(first) = first.filter(|_| arriving) {
            let first = focuses[first].clone();
            window.defer(cx, move |window, cx| window.focus(&first, cx));
        }
        let row_inset = theme.space(2.5);
        let rows = v_flex()
            .children(empty)
            .child(v_flex().mx(-row_inset).children(rows));
        let panel = v_flex()
            .id(SharedString::from(format!("{}-servers", self.id)))
            .role(Role::Group)
            .aria_label("Servers")
            .track_focus(&list)
            .w_full()
            .max_w(FORM_WIDTH)
            .on_key_down(move |event, window, cx| {
                let Some(step) = Step::from_key(event, Axis::Vertical) else {
                    return;
                };
                let at = focuses.iter().position(|focus| focus.is_focused(window));
                let to = nav::step(at, focuses.len(), step, true, |row| offered[row]);
                if let Some(to) = to {
                    nav::request_reveal(cx);
                    window.focus(&focuses[to], cx);
                    cx.stop_propagation();
                }
            });
        let Some(scroll) = self.scroll else {
            return panel
                .children(status.map(|status| status.border_b_1().mb(theme.space(1.0))))
                .child(rows);
        };
        let inset = row_inset + FOCUS_RING;
        panel
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .mx(-inset)
                    .child(
                        div()
                            .id((self.id, 2_usize))
                            .min_h_0()
                            .overflow_y_scroll()
                            .scrollbar_width(Scrollbar::GUTTER)
                            .track_scroll(&scroll)
                            .px(inset)
                            .py(FOCUS_RING)
                            .child(nav::pane_start(scroll.clone()))
                            .child(rows)
                            .child(nav::pane_end()),
                    )
                    .child(Scrollbar::new((self.id, 3_usize), scroll)),
            )
            .children(status.map(|status| status.border_t_1().mr(Scrollbar::GUTTER)))
    }
}

struct Choice {
    label: SharedString,
    variant: Variant,
    reply: fn(usize) -> DialogReply,
}

impl Choice {
    fn all(request: &DialogRequest) -> Vec<Self> {
        let choice = |label, variant, reply| Self {
            label,
            variant,
            reply,
        };
        let accept = |_| DialogReply::Accept { text: None };
        let cancel = |label| choice(label, Variant::Ghost, |_| DialogReply::Cancel);
        match request {
            DialogRequest::Alert { .. } => {
                vec![choice("Continue".into(), Variant::Primary, accept)]
            }
            DialogRequest::Confirm {
                confirm,
                cancel: no,
                ..
            } => vec![
                choice(
                    label(confirm.as_deref(), "Confirm"),
                    Variant::Primary,
                    accept,
                ),
                cancel(label(no.as_deref(), "Cancel")),
            ],
            DialogRequest::Choose { choices, .. } => choices
                .iter()
                .map(|name| choice(name.clone().into(), Variant::Secondary, DialogReply::Pick))
                .chain([cancel("Cancel".into())])
                .collect(),
            DialogRequest::Prompt { .. } => Vec::new(),
        }
    }
}

fn wrapped(theme: &Theme, id: SharedString, label: SharedString) -> Button {
    Button::new(id, label.clone())
        .max_w_full()
        .h_auto()
        .min_h(theme.layout.control)
        .py(theme.space(1.0))
        .child(div().min_w_0().whitespace_normal().child(label))
}

impl Manager {
    pub(super) fn blocker_section(
        &self,
        theme: &Theme,
        account: &Account,
        blocker: &Blocker,
        tab: Option<&TabSummary>,
        cx: &mut Context<Self>,
    ) -> Div {
        let script = tab.and_then(|tab| tab.status.name.as_ref());
        let actions = || {
            h_flex()
                .debug_selector(|| "blocker-fixes".into())
                .flex_wrap()
                .gap(theme.space(1.5))
                .mt(theme.space(1.5))
        };
        let body = match blocker {
            Blocker::Dialog { tab, dialog } => self.dialog_reply(theme, *tab, dialog, cx),
            Blocker::Account(Problem::MissingInput) => self.missing_inputs(theme, cx),
            Blocker::Account(Problem::ChooseServer) => {
                div().mt(theme.space(1.5)).children(tab.map(|tab| {
                    let number = tab.id.number();
                    let connect =
                        with(cx, move |this, server, cx| this.connect(number, server, cx));
                    ServerList::new("server", vec![server_of(tab)], connect)
                }))
            }
            _ => {
                let mut fixes = self.quick_fix(account, blocker, cx).into_iter();
                actions()
                    .children(fixes.next().map(|fix| fix.variant(Variant::Primary)))
                    .children(fixes.map(|fix| fix.variant(Variant::Ghost)))
            }
        };
        v_flex()
            .id("blocker")
            .role(Role::Group)
            .aria_label(blocker.heading(script))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                }
            }))
            .flex_none()
            .px(theme.space(4.0))
            .pt(theme.space(2.5))
            .pb(theme.space(4.0))
            .gap(theme.space(0.5))
            .child(
                div()
                    .text_size(small(theme))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.warning)
                    .child(blocker.heading(script)),
            )
            .children(blocker.message().map(|message| {
                let lines: Vec<_> = message.lines().take(ERROR_LINES).collect();
                div()
                    .max_w(theme.typography.body * 40.0)
                    .line_clamp(ERROR_LINES)
                    .child(lines.join("\n"))
            }))
            .child(body)
            .map(|section| div().child(section))
    }

    fn dialog_reply(
        &self,
        theme: &Theme,
        tab: u64,
        dialog: &ActiveDialog,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = dialog.reply_id;
        let (DialogRequest::Alert { title, .. }
        | DialogRequest::Confirm { title, .. }
        | DialogRequest::Prompt { title, .. }
        | DialogRequest::Choose { title, .. }) = &dialog.request;
        let title = title.clone().filter(|title| !title.trim().is_empty());
        let titled = title.is_some();
        let text = || div().max_w(theme.typography.body * 40.0);
        let answers = match self.answering().and_then(|shown| shown.prompt.as_ref()) {
            Some(input) => self.prompt_reply(tab, id, input, cx),
            None => h_flex().flex_wrap().children(
                Choice::all(&dialog.request)
                    .into_iter()
                    .enumerate()
                    .map(|(at, choice)| {
                        let key = SharedString::from(format!("reply-{}-{at}", id.0));
                        let reply = choice.reply;
                        wrapped(theme, key, choice.label)
                            .variant(choice.variant)
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                if event.click_count() == 1 {
                                    this.reply(tab, id, reply(at), cx);
                                }
                            }))
                    }),
            ),
        };
        v_flex()
            .gap(theme.space(0.5))
            .children(title.map(|title| text().font_weight(FontWeight::SEMIBOLD).child(title)))
            .child(
                text()
                    .map(|message| {
                        if titled {
                            message.text_color(theme.muted_foreground)
                        } else {
                            message.font_weight(FontWeight::MEDIUM)
                        }
                    })
                    .child(dialog.request.message().to_owned()),
            )
            .child(answers.gap(theme.space(1.5)).mt(theme.space(1.0)))
    }

    fn prompt_reply(
        &self,
        tab: u64,
        dialog: DialogId,
        input: &Entity<Input>,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = |name: &str| SharedString::from(format!("prompt-{name}-{}", dialog.0));
        let typed_in = input.focus_handle(cx);
        h_flex()
            .max_w(FORM_WIDTH)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .key_context(PROMPT)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key != "enter" {
                            return;
                        }
                        cx.stop_propagation();
                        if !event.is_held && !event.keystroke.modifiers.modified() {
                            this.typed_in(typed_in.clone());
                            this.send_prompt(tab, dialog, cx);
                        }
                    }))
                    .child(input.clone()),
            )
            .child(
                Button::new(key("send"), "Send")
                    .variant(Variant::Primary)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 1 {
                            this.send_prompt(tab, dialog, cx);
                        }
                    })),
            )
            .child(
                Button::new(key("cancel"), "Cancel")
                    .variant(Variant::Ghost)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 1 {
                            this.reply(tab, dialog, DialogReply::Cancel, cx);
                        }
                    })),
            )
    }

    fn send_prompt(&mut self, tab: u64, dialog: DialogId, cx: &mut Context<Self>) {
        let Some(input) = self
            .answering()
            .filter(|shown| shown.answers(tab, dialog))
            .and_then(|shown| shown.prompt.as_ref())
        else {
            return;
        };
        let text = Some(input.read(cx).text().to_owned());
        self.reply(tab, dialog, DialogReply::Accept { text }, cx);
    }

    fn missing_inputs(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let body = v_flex()
            .max_w(FORM_WIDTH)
            .gap(theme.space(3.0))
            .mt(theme.space(1.5));
        let note = |text: &'static str| {
            div()
                .text_size(small(theme))
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let Some(missing) = self.missing() else {
            return body;
        };
        let (form, sending) = match &missing.state {
            MissingState::Loading { .. } => {
                return body.child(loading(theme, "missing-inputs-loading", "Loading inputs…"));
            }
            MissingState::Unread(problem) => {
                return body
                    .child(
                        div()
                            .id("inputs-unavailable")
                            .role(Role::Status)
                            .aria_label(problem.clone())
                            .text_color(theme.destructive)
                            .child(problem.clone()),
                    )
                    .child(
                        h_flex().child(
                            Button::new("read-inputs-again", "Try again")
                                .variant(Variant::Ghost)
                                .size(Size::Small)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.read_missing_again(cx)),
                                ),
                        ),
                    );
            }
            MissingState::Ready { form, sending, .. } => (form, *sending),
        };
        let unready = problem(form.read(cx));
        body.children(inputs_form::elements(form, theme, cx)).child(
            h_flex()
                .flex_wrap()
                .gap(theme.space(1.5))
                .child(
                    Button::new("run-with-inputs", "Run with these inputs")
                        .variant(Variant::Primary)
                        .busy(sending)
                        .disabled(unready.is_some())
                        .when_some(unready, Button::tooltip)
                        .on_click(cx.listener(|this, _, _, cx| this.run_with_inputs(cx))),
                )
                .child(note("This run only. Saved inputs stay the same.")),
        )
    }

    fn inputs_read(&mut self, asked: &Asking, read: ScriptInputsSnapshot, cx: &mut Context<Self>) {
        let Some(missing) = self
            .missing_mut()
            .filter(|missing| missing.asking == *asked)
        else {
            return;
        };
        let typed = match &missing.state {
            MissingState::Ready { form, .. } => form.read(cx).usable_values(),
            MissingState::Loading { .. } | MissingState::Unread(_) => Values::new(),
        };
        missing.state = match read {
            ScriptInputsSnapshot::Read {
                definition,
                current,
                defaults,
                ..
            } => {
                let definition = definition.unwrap_or_else(|| Definition::new(Vec::new()));
                let (shown, start) = missing_fields(definition.clone(), &current, &defaults);
                let start = fitting(&shown, &[&typed, &start]);
                let shown = Declared {
                    meta: Meta::default(),
                    inputs: Ok(Some(shown)),
                };
                let form = cx.new(|cx| {
                    let file = ScriptFile::new(&asked.script, None);
                    InputsForm::queued(Some(file), &start, Ok(shown), None, cx)
                        .errors_after_a_visit(cx)
                });
                let changes = [
                    cx.observe(&form, |_, _, cx| cx.notify()),
                    cx.subscribe(&form, |this, _, _: &Submitted, cx| this.run_with_inputs(cx)),
                ];
                MissingState::Ready {
                    form,
                    definition,
                    defaults,
                    sending: false,
                    _changes: changes,
                }
            }
            ScriptInputsSnapshot::Broken(_) => {
                MissingState::Unread(TabRefusal::Broken.message().into())
            }
            ScriptInputsSnapshot::DotnetUnavailable(failure) => {
                MissingState::Unread(dotnet_refusal(failure))
            }
            ScriptInputsSnapshot::Unreadable => MissingState::Unread(INPUTS_UNREADABLE.into()),
        };
        cx.notify();
    }

    fn run_with_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(missing) = self.missing_mut() else {
            return;
        };
        let asked = missing.asking.clone();
        let MissingState::Ready {
            form,
            definition,
            defaults,
            sending: sending @ false,
            ..
        } = &mut missing.state
        else {
            return;
        };
        let Some(edited) = form.read(cx).edited() else {
            return;
        };
        let Some(saved) = script_inputs::for_launch(&asked.script, cx) else {
            return self.refuse(INPUTS_UNREADABLE, cx);
        };
        let (_, mut values) = missing_fields(definition.clone(), &saved.current, defaults);
        values.extend(edited);
        *sending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ran = commands::run_script(
                ScriptTarget::Tab(asked.tab),
                RunMode::AnswerInputs(asked.job),
                ScriptRef::Path(asked.script.clone()),
                RunInputs::Overrides(values),
                cx,
            )
            .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(MissingState::Ready { sending, .. }) = this
                    .missing_mut()
                    .filter(|missing| missing.asking == asked)
                    .map(|missing| &mut missing.state)
                {
                    *sending = ran.is_ok();
                    if matches!(ran, Err(TabRefusal::Inputs)) {
                        read_missing(asked, cx).detach();
                    }
                }
                this.command(ran, cx);
            });
        })
        .detach();
    }

    pub(super) fn connect(&mut self, tab: u64, server: String, cx: &mut Context<Self>) {
        let refused = change_server(tab, server, cx).err();
        let account = self.page.account().map(std::slice::from_ref);
        let named = AccountsStore::read(cx).named(account.unwrap_or_default());
        let refused = named.into_iter().zip(refused).collect();
        self.answered("change server on", HashSet::new(), refused, cx);
    }
}

pub(super) fn server_of(tab: &TabSummary) -> Option<SharedString> {
    tab.status.place.as_ref()?.server.clone()
}

pub(super) fn change_server(tab: u64, server: String, cx: &mut App) -> Result<(), &'static str> {
    let selection = ServerSelection::Connect { tab, server };
    commands::select_server(selection, cx).map_err(|error| match error {
        ServerSelectionError::Gone => TabRefusal::Gone.message(),
        ServerSelectionError::UnknownServer => {
            ServerDirectory::refresh(cx);
            "Choose a server from the latest list."
        }
        _ => TabRefusal::NotNow.message(),
    })
}

fn label(label: Option<&str>, fallback: &'static str) -> SharedString {
    label.map_or_else(|| fallback.into(), |label| label.to_owned().into())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{
        tabs::jobs::ScriptPhase,
        tabs::presence::{
            Login, ScriptState, Summary, Waits,
            fixtures::{online, signing_in},
        },
        windows::glance::Glance,
    };

    #[test]
    fn each_blocked_state_names_what_stopped_it_and_offers_its_fix() {
        let disconnected = signing_in(Login::Disconnected(Relogin::GaveUp("no server".into())));
        let failed = online("/s/daily.ts", ScriptPhase::Failed("bank is full".into()));
        let held = |relogin| {
            let script = ScriptState::test("/s/daily.ts", ScriptPhase::Held, None);
            Presence::Open(Summary::test(Login::Disconnected(relogin), Some(script)))
        };
        let cases = [
            (
                disconnected,
                "Disconnected",
                Some("Auto-relogin gave up"),
                Quick::LogIn { edit: false },
            ),
            (
                held(Relogin::Off),
                "Disconnected",
                Some("Auto relogin is off"),
                Quick::LogIn { edit: false },
            ),
            (
                held(Relogin::On),
                "Disconnected",
                None,
                Quick::LogIn { edit: false },
            ),
            (
                signing_in(Login::Failed("wrong password".into())),
                "Login failed",
                Some("Wrong password"),
                Quick::LogIn { edit: true },
            ),
            (
                signing_in(Login::Broken("renderer failed".into())),
                "Couldn't start",
                Some("Renderer failed"),
                Quick::Close,
            ),
            (
                Presence::Unopened("no window".into()),
                "Couldn't open",
                Some("No window"),
                Quick::Launch,
            ),
            (failed, "Script error", Some("Bank is full"), Quick::Restart),
        ];
        for (presence, heading, message, quick) in cases {
            let blocker = Blocker::of(&presence, None).expect(heading);
            assert_eq!(blocker.heading(None), heading);
            assert_eq!(blocker.message().as_deref(), message, "{heading}");
            assert_eq!(blocker.quick(), quick, "{heading}");
        }
    }

    #[test]
    fn a_lost_login_comes_before_the_inputs_its_script_waits_for() {
        let cases = [
            (Login::ChooseServer, None, "Choose server"),
            (
                Login::Disconnected(Relogin::Off),
                Some("Disconnected"),
                "Disconnected",
            ),
            (
                Login::Failed("wrong password".into()),
                Some("Login failed"),
                "Wrong username or password.",
            ),
            (Login::LoggedOut, Some("Not logged in"), "Not logged in"),
            (Login::Reconnecting, None, "Missing inputs"),
            (Login::Online, None, "Missing inputs"),
        ];
        for (login, heading, detail) in cases {
            let script = ScriptState::test("/s/daily.ts", ScriptPhase::NeedsInput, None);
            let presence = Presence::Open(Summary::test(login.clone(), Some(script)));
            let found = Blocker::of(&presence, None).map(|blocker| blocker.heading(None));
            assert_eq!(found.as_deref(), heading, "{login:?}");
            let glance = Glance::of(&presence, None, Instant::now());
            assert!(glance.standing.needs_you(), "{login:?}");
            assert_eq!(glance.detail.as_deref(), Some(detail), "{login:?}");
        }
    }

    #[test]
    fn working_idle_and_closed_accounts_have_no_blocker() {
        for presence in [
            online("/s/daily.ts", ScriptPhase::Running),
            online("/s/daily.ts", ScriptPhase::Finished),
            Presence::Open(Summary::test(Login::Loading(Some(40)), None)),
            Presence::Waiting(Waits::ToOpen(None)),
            Presence::Closed(None),
        ] {
            assert!(Blocker::of(&presence, None).is_none(), "{presence:?}");
        }
    }
}
