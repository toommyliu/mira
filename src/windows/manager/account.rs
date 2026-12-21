use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, NoAction, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, PointerCursor as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Align, Button, DropdownMenu, Icon, Input, MenuItem,
        button::{Size, Variant},
        small_icon,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Ask, Manager, PickServer, Topic,
    blocker::{Blocker, Fix},
    tab_of,
    view::{Grid, server_items},
};
use crate::{
    accounts::{Account, AccountId},
    fleet::{
        commands::{self, ScriptInputsSnapshot, ServerSelection, TabRefusal},
        servers::ServerDirectory,
        view::FleetSnapshot,
    },
    script_inputs::{Declared, Meta},
    scripting::{DialogId, DialogRequest},
    tabs::{
        access::TabSummary,
        dialogs::{ActiveDialog, DialogReply},
        jobs::ScriptPhase,
        presence::{Login, MemberStatus, Presence},
        queue::QueuedJobId,
        registry::TabRegistry,
        script::QueuedJobSummary,
        script_catalog,
    },
    windows::{
        account_card::{CardJob, card},
        inputs_form::{self, InputsForm},
        script_dialog::{Content, Responses},
    },
};

pub(super) struct Answer {
    tab: u64,
    dialog: DialogId,
    pub(super) text: Option<Entity<Input>>,
    replied: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    Key,
    Pointer,
}

pub(super) struct InputsFix {
    account: AccountId,
    tab: u64,
    revision: u64,
    script: PathBuf,
    state: FixState,
    submitting: bool,
}

impl InputsFix {
    fn is(&self, account: &AccountId, tab: u64, revision: u64, script: &Path) -> bool {
        self.account == *account
            && self.tab == tab
            && self.revision == revision
            && self.script == script
    }
}

const PROMPT: &str = "ManagerPrompt";
const ANSWER_STALE: &str =
    "That tab changed while you were filling in the inputs. Check them, then run again.";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        NoAction,
        Some(&format!("{PROMPT} > Input")),
    )]);
}

enum FixState {
    Reading {
        _inspect: Task<()>,
    },
    Ready {
        form: Entity<InputsForm>,
        _edits: Subscription,
    },
    Plain,
    Broken(SharedString),
    Unreadable,
}

impl Manager {
    pub(super) fn sync_blocker(&mut self, fleet: &FleetSnapshot, cx: &mut Context<Self>) {
        let Some(id) = self.page.account().cloned() else {
            self.answer = None;
            self.fix = None;
            return;
        };
        let tab = tab_of(fleet, &id);
        let blocker = fleet
            .presence(&id)
            .and_then(|presence| Blocker::of(presence, tab));
        match (&blocker, tab) {
            (Some(Blocker::Prompt(Some(dialog))), Some(tab)) => {
                self.ask_for(tab.id.number(), dialog, cx);
            }
            _ => {
                self.answer = None;
                self.prompt_armed = true;
            }
        }
        match (blocker, tab) {
            (Some(Blocker::MissingInput(script)), Some(tab)) => {
                let number = tab.id.number();
                if self.fix.as_ref().is_none_or(|fix| {
                    fix.account != id || fix.tab != number || fix.script != script
                }) {
                    self.load_fix(id, number, tab.controls.revision, script, cx);
                }
            }
            _ => self.fix = None,
        }
    }

    fn ask_for(&mut self, tab: u64, dialog: &ActiveDialog, cx: &mut Context<Self>) {
        if self
            .answer
            .as_ref()
            .is_some_and(|answer| answer.tab == tab && answer.dialog == dialog.reply_id)
        {
            return;
        }
        let text = match &dialog.request {
            DialogRequest::Prompt {
                default,
                placeholder,
                ..
            } => {
                let (default, placeholder) = (default.clone(), placeholder.clone());
                Some(cx.new(|cx| {
                    let mut input = Input::new("Answer", cx);
                    if let Some(placeholder) = placeholder {
                        input = input.placeholder(placeholder);
                    }
                    input.set_text(default.unwrap_or_default(), cx);
                    input
                }))
            }
            _ => None,
        };
        self.answer = Some(Answer {
            tab,
            dialog: dialog.reply_id,
            text,
            replied: false,
        });
    }

    fn load_fix(
        &mut self,
        account: AccountId,
        tab: u64,
        revision: u64,
        script: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let inspect = cx.spawn({
            let (account, script) = (account.clone(), script.clone());
            async move |this, cx| {
                let snapshot = commands::inspect_script_inputs(script.clone(), cx).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(fix) = this.fix.as_mut().filter(|fix| {
                        fix.is(&account, tab, revision, &script)
                            && matches!(fix.state, FixState::Reading { .. })
                    }) else {
                        return;
                    };
                    fix.state = match snapshot {
                        ScriptInputsSnapshot::TypeScript {
                            definition: Some(definition),
                            mut current,
                            defaults,
                            ..
                        } => {
                            for (key, value) in defaults {
                                current.entry(key).or_insert(value);
                            }
                            let read = Ok(Declared {
                                meta: Meta::default(),
                                inputs: Ok(Some(definition)),
                            });
                            let file = inputs_form::ScriptFile::new(&script, None);
                            let form = cx
                                .new(|cx| InputsForm::queued(Some(file), &current, read, None, cx));
                            let edits = cx.observe(&form, |_, _, cx| cx.notify());
                            FixState::Ready {
                                form,
                                _edits: edits,
                            }
                        }
                        ScriptInputsSnapshot::TypeScript { .. }
                        | ScriptInputsSnapshot::Skua { .. } => FixState::Plain,
                        ScriptInputsSnapshot::Broken(message) => FixState::Broken(message.into()),
                        ScriptInputsSnapshot::Unreadable => FixState::Unreadable,
                    };
                    cx.notify();
                });
            }
        });
        self.fix = Some(InputsFix {
            account,
            tab,
            revision,
            script,
            state: FixState::Reading { _inspect: inspect },
            submitting: false,
        });
    }

    fn shown_tab(&self, cx: &App) -> Option<u64> {
        let id = self.page.account()?;
        let fleet = self.fleet.read(cx).snapshot();
        Some(tab_of(fleet, id)?.id.number())
    }

    fn reply(
        &mut self,
        tab: u64,
        dialog: DialogId,
        reply: DialogReply,
        by: By,
        cx: &mut Context<Self>,
    ) -> bool {
        if by == By::Key && !self.prompt_armed {
            return false;
        }
        let Some(answer) = self
            .answer
            .as_mut()
            .filter(|answer| answer.tab == tab && answer.dialog == dialog && !answer.replied)
        else {
            return false;
        };
        let done = commands::reply_dialog(tab, dialog, reply, cx);
        let replied = done.is_ok();
        if replied {
            answer.replied = true;
            if by == By::Key {
                self.prompt_armed = false;
            }
        }
        self.command(done, cx);
        replied
    }

    fn answer_prompt(
        &mut self,
        tab: u64,
        dialog: DialogId,
        accept: bool,
        by: By,
        cx: &mut Context<Self>,
    ) -> bool {
        let reply = if accept {
            DialogReply::Accept {
                text: self
                    .answer
                    .as_ref()
                    .and_then(|answer| answer.text.as_ref())
                    .map(|text| text.read(cx).text().to_owned()),
            }
        } else {
            DialogReply::Cancel
        };
        self.reply(tab, dialog, reply, by, cx)
    }

    pub(super) fn submit_fix(&mut self, cx: &mut Context<Self>) {
        let Some(fix) = self.fix.as_mut().filter(|fix| !fix.submitting) else {
            return;
        };
        let FixState::Ready { form, .. } = &fix.state else {
            return;
        };
        let Some(values) = form.read(cx).edited() else {
            return;
        };
        fix.submitting = true;
        cx.notify();
        let (account, tab, revision, script) = (
            fix.account.clone(),
            fix.tab,
            fix.revision,
            fix.script.clone(),
        );
        cx.spawn(async move |this, cx| {
            let done = commands::answer_inputs(tab, revision, script.clone(), values, cx).await;
            this.update(cx, |this, cx| {
                let fix = this
                    .fix
                    .as_mut()
                    .filter(|fix| fix.is(&account, tab, revision, &script));
                if done.is_err()
                    && let Some(fix) = fix
                {
                    fix.submitting = false;
                    if done == Err(TabRefusal::Stale)
                        && let Some(view) = TabRegistry::find(tab, cx)
                    {
                        fix.revision = view.controls.revision;
                        this.warn(Topic::Actions, ANSWER_STALE);
                        return cx.notify();
                    }
                }
                this.command(done, cx);
            })
        })
        .detach();
    }

    pub(super) fn connect(&mut self, tab: u64, server: String, cx: &mut Context<Self>) {
        match commands::select_server(ServerSelection::Connect { tab, server }, cx) {
            Ok(()) => self.settle(Topic::Actions),
            Err(error) => self.warn(Topic::Actions, error.to_string()),
        }
        cx.notify();
    }

    fn prefer_server(
        &mut self,
        account: AccountId,
        server: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match commands::select_server(ServerSelection::Preference { account, server }, cx) {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the accounts: {error}")),
        }
        cx.notify();
    }

    fn queue_command(
        &mut self,
        command: impl FnOnce(u64, &mut App) -> Result<(), commands::TabRefusal>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.shown_tab(cx) else {
            return;
        };
        let done = command(tab, cx);
        self.command(done, cx);
    }

    fn move_queued(&mut self, id: QueuedJobId, to: usize, cx: &mut Context<Self>) {
        self.queue_cursor = Some(id);
        self.queue_command(|tab, cx| commands::move_queued(tab, id, to, cx), cx);
    }

    fn ask_skip(&mut self, account: &Account, cx: &mut Context<Self>) {
        let Some(tab) = TabRegistry::account_tab(&account.id(), cx) else {
            return;
        };
        let Some(revision) = TabRegistry::find(tab, cx).map(|view| view.controls.revision) else {
            return;
        };
        let fleet = self.fleet.read(cx).snapshot();
        let script = tab_of(fleet, &account.id())
            .and_then(|tab| tab.status.script.shown.as_ref())
            .map(|shown| script_catalog::name(&shown.entry, cx));
        self.ask(
            Ask::Skip {
                name: account.name.clone(),
                script: script.map_or_else(|| "the current script".into(), String::from),
                tab,
                revision,
            },
            cx,
        );
    }

    pub(super) fn skip_now(&mut self, tab: u64, revision: u64, cx: &mut Context<Self>) {
        let done =
            commands::check_tab(tab, revision, cx).and_then(|_| commands::skip_current(tab, cx));
        self.command(done, cx);
    }

    pub(super) fn clear_now(&mut self, tab: u64, revision: u64, cx: &mut Context<Self>) {
        let done =
            commands::check_tab(tab, revision, cx).and_then(|_| commands::clear_waiting(tab, cx));
        self.command(done, cx);
    }

    fn step_queue_cursor(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.page.account() else {
            return false;
        };
        let fleet = self.fleet.read(cx).snapshot().clone();
        let Some(tab) = tab_of(&fleet, id) else {
            return false;
        };
        let waiting = &tab.queue[waiting_range(&tab.queue)];
        let at = self
            .queue_cursor
            .and_then(|cursor| waiting.iter().position(|job| job.id == cursor));
        let to = match at {
            Some(at) => at
                .saturating_add_signed(by)
                .min(waiting.len().saturating_sub(1)),
            None => 0,
        };
        let Some(job) = waiting.get(to) else {
            return false;
        };
        self.queue_cursor = Some(job.id);
        cx.notify();
        true
    }

    fn queue_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.shift {
            return;
        }
        let by = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        let handled = if modifiers.alt {
            self.step_queued(by, cx)
        } else {
            self.step_queue_cursor(by, cx)
        };
        if handled {
            cx.stop_propagation();
        }
    }

    fn step_queued(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(cursor) = self.queue_cursor else {
            return false;
        };
        let Some(id) = self.page.account() else {
            return false;
        };
        let fleet = self.fleet.read(cx).snapshot().clone();
        let Some(tab) = tab_of(&fleet, id) else {
            return false;
        };
        let waiting = waiting_range(&tab.queue);
        let Some(at) = tab.queue.iter().position(|job| job.id == cursor) else {
            return false;
        };
        let Some(to) = at
            .checked_add_signed(by)
            .filter(|to| waiting.contains(to) && waiting.contains(&at))
        else {
            return false;
        };
        self.move_queued(cursor, to, cx);
        true
    }

    pub(super) fn server_menu(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        current: Option<&str>,
        pick: PickServer,
        variant: Variant,
        cx: &App,
    ) -> DropdownMenu {
        let muted = cx.theme().muted_foreground;
        let servers = ServerDirectory::servers(cx).to_vec();
        let current = current.map(str::to_owned);
        let id = id.into();
        DropdownMenu::new(id.clone())
            .max_height(px(320.0))
            .align(Align::End)
            .trigger(
                Button::new(SharedString::from(format!("{id}-trigger")), label)
                    .variant(variant)
                    .size(Size::Small)
                    .end_slot(small_icon(Icon::ChevronDown, muted)),
            )
            .items(move |_, cx| server_items(&servers, Some(current.as_deref()), cx.theme(), &pick))
    }

    fn fix_button(
        &self,
        account: &Account,
        blocker: &Blocker,
        tab: Option<&TabSummary>,
        variant: Variant,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let fix = blocker.fix();
        let id = SharedString::from(format!("fix-{}", account.username));
        if fix == Fix::Connect {
            let tab = tab?.id.number();
            let this = cx.weak_entity();
            let pick: PickServer = Rc::new(move |server, _, cx| {
                if let Some(server) = server {
                    this.update(cx, |manager, cx| manager.connect(tab, server, cx))
                        .ok();
                }
            });
            return Some(
                self.server_menu(id, fix.label(), None, pick, variant, cx)
                    .into_any_element(),
            );
        }
        let target = account.clone();
        Some(
            Button::new(id, fix.label())
                .variant(variant)
                .size(Size::Small)
                .on_click(cx.listener(move |this, _, _, cx| match fix {
                    Fix::Answer | Fix::SetInputs => this.open_page(target.id(), cx),
                    Fix::LogIn | Fix::TryAgain => this.launch(vec![target.clone()], cx),
                    Fix::EditLogin => this.edit(Some(&target), cx),
                    Fix::CloseTab => this.close(vec![target.clone()], cx),
                    Fix::Restart => this.restart(&target, cx),
                    Fix::Connect => {}
                }))
                .into_any_element(),
        )
    }

    pub(super) fn needs_row(
        &self,
        account: &Account,
        blocker: &Blocker,
        tab: Option<&TabSummary>,
        grid: &Grid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let (ink, ..) = theme.tone(blocker.tone());
        let detail = blocker.detail(|path| script_catalog::name(path, cx));
        let id = account.id();
        let marked = self.marked.ids.contains(&id);
        let focused = grid.cursor.as_ref() == Some(&id);
        let order = grid.order.clone();
        let selector = format!("needs-{}", account.username);
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .role(Role::Row)
            .aria_label(format!("{}, {}", account.name, blocker.label()))
            .aria_selected(marked)
            .min_w_0()
            .h(px(40.0))
            .gap(theme.space(3.0))
            .px(theme.space(3.0))
            .pointer_cursor(theme)
            .map(|row| {
                if marked {
                    row.bg(theme
                        .primary
                        .opacity(if theme.dark_mode { 0.1 } else { 0.05 }))
                } else {
                    row.hover(|row| row.bg(theme.secondary.opacity(0.5)))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.overview_focus, cx);
                let modifiers = event.modifiers();
                if modifiers.platform || modifiers.shift {
                    this.mark(id.clone(), modifiers, &order, cx);
                } else {
                    this.open_page(id.clone(), cx);
                }
            }))
            .when(focused, |row| {
                row.child(theme.halo(theme.ring.opacity(0.5), px(0.0), px(-2.0), px(2.0)))
            })
            .child(
                div()
                    .w(px(128.0))
                    .flex_none()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(account.name.clone()),
            )
            .child(
                div()
                    .w(px(112.0))
                    .flex_none()
                    .truncate()
                    .text_color(ink)
                    .child(blocker.label()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(typography.secondary)
                    .text_color(theme.muted_foreground)
                    .child(detail),
            )
            .child(
                div()
                    .flex_none()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(self.fix_button(account, blocker, tab, Variant::Outline, cx)),
            )
            .into_any_element()
    }

    fn show_button(&self, account: &Account, cx: &mut Context<Self>) -> AnyElement {
        let target = account.clone();
        Button::new("fix-show", "Show in Client")
            .variant(Variant::Primary)
            .size(Size::Small)
            .on_click(cx.listener(move |this, _, _, cx| this.show_account(target.clone(), cx)))
            .into_any_element()
    }

    fn prompt(
        &self,
        tab: u64,
        dialog: &ActiveDialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let reply_id = dialog.reply_id;
        let script = script_catalog::name(&dialog.script, cx);
        let content = Content::of(&dialog.request, &script);
        let mut body = vec![
            div()
                .text_color(theme.foreground)
                .child(content.message.clone())
                .into_any_element(),
        ];
        let Some(answer) = self
            .answer
            .as_ref()
            .filter(|answer| answer.tab == tab && answer.dialog == reply_id)
        else {
            return (body, Vec::new());
        };
        if let Some(text) = &answer.text {
            body.push(
                div()
                    .key_context(PROMPT)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key != "enter" {
                            return;
                        }
                        cx.stop_propagation();
                        if !event.is_held
                            && !event.keystroke.modifiers.modified()
                            && this.answer_prompt(tab, reply_id, true, By::Key, cx)
                        {
                            window.focus(&this.focus, cx);
                        }
                    }))
                    .child(text.clone())
                    .into_any_element(),
            );
        }
        let click = |accept: bool| {
            cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 1 {
                    this.answer_prompt(tab, reply_id, accept, By::Pointer, cx);
                }
            })
        };
        let controls = match content.responses {
            Responses::Answer { cancel, accept } => {
                let accept = match dialog.request {
                    DialogRequest::Alert { .. } => "Continue".into(),
                    DialogRequest::Prompt { .. } => "Submit".into(),
                    _ => accept,
                };
                cancel
                    .map(|cancel| {
                        Button::new(("prompt-cancel", reply_id.0), cancel)
                            .size(Size::Small)
                            .on_click(click(false))
                            .into_any_element()
                    })
                    .into_iter()
                    .chain([Button::new(("prompt-accept", reply_id.0), accept)
                        .variant(Variant::Primary)
                        .size(Size::Small)
                        .on_click(click(true))
                        .into_any_element()])
                    .collect()
            }
            Responses::Choose(choices) => choices
                .into_iter()
                .enumerate()
                .map(|(at, choice)| {
                    div()
                        .id(("prompt-pick", at))
                        .child(
                            Button::new(("prompt-pick", reply_id.0), choice)
                                .size(Size::Small)
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    if event.click_count() == 1 {
                                        this.reply(
                                            tab,
                                            reply_id,
                                            DialogReply::Pick(at),
                                            By::Pointer,
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        (body, controls)
    }

    fn blocker_card(
        &self,
        account: &Account,
        blocker: &Blocker,
        tab: Option<&TabSummary>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let (ink, _, _) = theme.tone(blocker.tone());
        let detail = blocker.detail(|path| script_catalog::name(path, cx));
        let (body, controls): (Vec<AnyElement>, Vec<AnyElement>) = match (blocker, tab) {
            (Blocker::Prompt(Some(dialog)), Some(tab)) => {
                self.prompt(tab.id.number(), dialog, theme, cx)
            }
            (Blocker::Prompt(_), _) => (
                vec![
                    div()
                        .text_color(theme.foreground)
                        .child(detail.clone())
                        .into_any_element(),
                ],
                vec![self.show_button(account, cx)],
            ),
            (Blocker::MissingInput(_), _) => {
                let mut body = vec![
                    div()
                        .text_color(theme.muted_foreground)
                        .child(detail.clone())
                        .into_any_element(),
                ];
                let mut controls = Vec::new();
                let submitting = self.fix.as_ref().is_some_and(|fix| fix.submitting);
                match self.fix.as_ref().map(|fix| &fix.state) {
                    Some(FixState::Ready { form, .. }) => {
                        body.extend(inputs_form::elements(form, theme, cx));
                        body.push(
                            div()
                                .text_caption(typography)
                                .text_color(theme.muted_foreground)
                                .child("Values apply to this run only.")
                                .into_any_element(),
                        );
                        controls.push(
                            Button::new("fix-run", "Run with these values")
                                .variant(Variant::Primary)
                                .size(Size::Small)
                                .busy(submitting)
                                .disabled(form.read(cx).edited().is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.submit_fix(cx)))
                                .into_any_element(),
                        );
                    }
                    Some(FixState::Reading { .. }) | None => body.push(
                        div()
                            .text_caption(typography)
                            .text_color(theme.muted_foreground)
                            .child("Reading inputs…")
                            .into_any_element(),
                    ),
                    Some(FixState::Broken(message)) => body.push(
                        div()
                            .text_color(theme.destructive)
                            .child(message.clone())
                            .into_any_element(),
                    ),
                    Some(FixState::Plain | FixState::Unreadable) => {
                        controls.push(self.show_button(account, cx));
                    }
                }
                (body, controls)
            }
            _ => (
                vec![
                    div()
                        .text_color(theme.foreground)
                        .child(detail.clone())
                        .into_any_element(),
                ],
                self.fix_button(account, blocker, tab, Variant::Primary, cx)
                    .into_iter()
                    .collect(),
            ),
        };
        v_flex()
            .id("blocker")
            .role(Role::Alert)
            .aria_label(blocker.label())
            .flex_none()
            .gap(theme.space(2.0))
            .p(theme.space(3.0))
            .rounded(theme.radius.panel)
            .bg(theme.card)
            .border_1()
            .border_color(ink.opacity(0.4))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink)
                    .child(blocker.label()),
            )
            .children(body)
            .when(!controls.is_empty(), |card| {
                card.child(
                    h_flex()
                        .flex_wrap()
                        .gap(theme.space(2.0))
                        .children(controls),
                )
            })
            .into_any_element()
    }

    fn queue_strip(
        &self,
        account: &Account,
        tab: &TabSummary,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let typography = theme.typography;
        let waiting = waiting_range(&tab.queue);
        let paused = tab.queue_paused;
        if waiting.is_empty() && !paused {
            return None;
        }
        let can_skip = tab.status.script.can_skip;
        let control = |id: &'static str, text: &'static str| {
            Button::new(id, text)
                .variant(Variant::Ghost)
                .size(Size::XSmall)
        };
        let header = h_flex()
            .gap(theme.space(1.0))
            .child(
                div()
                    .text_caption(typography)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child("Up next"),
            )
            .when(paused, |row| {
                row.child(
                    div()
                        .text_caption(typography)
                        .text_color(theme.warning)
                        .child("Paused"),
                )
            })
            .child(div().flex_1())
            .child(if paused {
                control("queue-resume", "Resume").on_click(
                    cx.listener(|this, _, _, cx| this.queue_command(commands::resume_queue, cx)),
                )
            } else {
                control("queue-pause", "Pause").on_click(
                    cx.listener(|this, _, _, cx| this.queue_command(commands::pause_queue, cx)),
                )
            })
            .when(can_skip, |row| {
                let account = account.clone();
                row.child(
                    control("queue-skip", "Skip current…")
                        .on_click(cx.listener(move |this, _, _, cx| this.ask_skip(&account, cx))),
                )
            })
            .when(!waiting.is_empty(), |row| {
                let ask = Ask::Clear {
                    name: account.name.clone(),
                    tab: tab.id.number(),
                    revision: tab.controls.revision,
                    waiting: waiting.len(),
                };
                row.child(
                    control("queue-clear", "Clear…")
                        .tooltip("Remove every script waiting in Up next")
                        .on_click(cx.listener(move |this, _, _, cx| this.ask(ask.clone(), cx))),
                )
            });
        let row = |job: &QueuedJobSummary, state: SharedString| {
            h_flex()
                .min_w_0()
                .h(px(28.0))
                .gap(theme.space(2.0))
                .px(theme.space(2.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(job.script_name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_caption(typography)
                        .font_features(tabular())
                        .text_color(theme.muted_foreground)
                        .child(state),
                )
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let first = waiting.start;
        let last = waiting.end.saturating_sub(1);
        for at in waiting.clone() {
            let job = &tab.queue[at];
            let id = job.id;
            let selected = self.queue_cursor == Some(id);
            let icon = |name: &'static str, glyph: Icon, label: &'static str| {
                Button::icon(
                    SharedString::from(format!("queue-{name}-{at}")),
                    glyph,
                    label,
                )
                .variant(Variant::Ghost)
                .size(Size::XSmall)
            };
            rows.push(
                row(job, format!("{}", at - first + 1).into())
                    .id(SharedString::from(format!("queued-{at}")))
                    .rounded(theme.radius.control)
                    .when(selected, |row| row.bg(theme.secondary))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.queue_cursor = Some(id);
                        window.focus(&this.queue_focus, cx);
                        cx.notify();
                    }))
                    .child(
                        icon("up", Icon::ChevronUp, "Move up")
                            .disabled(at == first)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.move_queued(id, at - 1, cx)),
                            ),
                    )
                    .child(
                        icon("down", Icon::ChevronDown, "Move down")
                            .disabled(at == last)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.move_queued(id, at + 1, cx)),
                            ),
                    )
                    .child(
                        icon("remove", Icon::X, "Remove from queue").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.queue_command(
                                    |tab, cx| commands::remove_queued(tab, id, cx),
                                    cx,
                                )
                            },
                        )),
                    )
                    .into_any_element(),
            );
        }
        Some(
            v_flex()
                .id("up-next")
                .role(Role::List)
                .aria_label("Up next")
                .track_focus(&self.queue_focus)
                .on_key_down(cx.listener(Self::queue_key))
                .flex_none()
                .gap(theme.space(0.5))
                .child(header)
                .children(rows)
                .into_any_element(),
        )
    }

    pub(super) fn account_page(
        &self,
        theme: &Theme,
        fleet: &FleetSnapshot,
        account: &Account,
        now: std::time::Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let id = account.id();
        let presence = fleet
            .presence(&id)
            .cloned()
            .unwrap_or(Presence::Closed(None));
        let status = fleet
            .accounts
            .get(&id)
            .map_or(MemberStatus::NotOpen, |member| member.status);
        let tab = tab_of(fleet, &id);
        let blocker = Blocker::of(&presence, tab);
        let shown = card(account, &presence, false, now);
        let open = presence.opened();
        let summary = presence.live();
        let state_ink = match status {
            MemberStatus::Failed => theme.destructive,
            MemberStatus::NeedsYou => theme.warning,
            _ => theme.muted_foreground,
        };
        let back = match self.page.scope() {
            super::Scope::All => SharedString::from("All accounts"),
            super::Scope::Setup(setup) => fleet
                .setup(setup)
                .map_or_else(|| "Setup".into(), |view| view.setup.name.clone().into()),
        };
        let crumb = Button::new("account-back", back)
            .variant(Variant::Ghost)
            .size(Size::Small)
            .start_slot(small_icon(Icon::ArrowLeft, theme.muted_foreground))
            .tooltip("Back (Esc)")
            .on_click(cx.listener(|this, _, _, cx| this.back(cx)));
        let shown_target = account.clone();
        let showable = tab.is_some() && summary.is_some();
        let header_end = h_flex()
            .gap(theme.space(1.0))
            .child(
                Button::new("show-in-client", "Show in Client")
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .disabled(!showable)
                    .tooltip(if showable {
                        "Bring this account's tab forward"
                    } else {
                        "Log in to show this account in Client"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_account(shown_target.clone(), cx)
                    })),
            )
            .child({
                let target = id.clone();
                Button::new("open-in-scripts", "Open in Scripts")
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .disabled(tab.is_none())
                    .tooltip(if tab.is_some() {
                        "Open Scripts for this account's tab"
                    } else {
                        "Log in to open this account in Scripts"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.open_in_scripts(&target, cx)))
            });
        let place = (!shown.place.text.is_empty()).then(|| shown.place.text.clone());
        let username = (!account.name.eq_ignore_ascii_case(&account.username))
            .then(|| SharedString::from(account.username.clone()));
        let facts: Vec<SharedString> = [username, shown.who.clone(), place]
            .into_iter()
            .flatten()
            .collect();
        let time = match &shown.job {
            CardJob::Line(line) if blocker.is_none() => line.time.clone(),
            _ => None,
        };
        let job = summary
            .filter(|summary| summary.login == Login::Online && summary.script.shown.is_some())
            .and_then(|summary| summary.name.as_ref())
            .map(|name| match time {
                Some(time) => format!("{name} · {time}"),
                None => name.to_string(),
            });
        let header = v_flex()
            .flex_none()
            .gap(theme.space(1.0))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(theme.space(3.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_title(typography)
                            .child(account.name.clone()),
                    )
                    .when(blocker.is_none(), |row| {
                        row.child(
                            div()
                                .flex_none()
                                .font_features(tabular())
                                .text_color(state_ink)
                                .child(shown.state.clone()),
                        )
                    })
                    .child(div().flex_1())
                    .child(header_end),
            )
            .when(!facts.is_empty(), |header| {
                header.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(typography.secondary)
                        .text_color(theme.muted_foreground)
                        .child(facts.join(" · ")),
                )
            })
            .children(job.map(|job| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(typography.secondary)
                    .font_features(tabular())
                    .child(job)
            }));
        let can_stop = presence.running().is_some() || presence.queued().is_some();
        let can_restart = summary.is_some_and(|summary| summary.script.can_retry);
        let fix_in_bar = blocker.as_ref().map(Blocker::fix);
        let action = |id: &'static str, text: &'static str| {
            Button::new(id, text)
                .variant(Variant::Ghost)
                .size(Size::Small)
        };
        let this = cx.weak_entity();
        let live = tab.filter(|_| {
            summary
                .is_some_and(|summary| matches!(summary.login, Login::Online | Login::ChooseServer))
        });
        let current_server = match live {
            Some(_) => summary
                .and_then(|summary| summary.place.as_ref())
                .and_then(|place| place.server.as_ref())
                .map(ToString::to_string),
            None => account.server.clone(),
        };
        let server_pick: PickServer = {
            let account = id.clone();
            let tab = live.map(|tab| tab.id.number());
            Rc::new(move |server, _, cx| {
                let account = account.clone();
                this.update(cx, |manager, cx| match (tab, server) {
                    (Some(tab), Some(server)) => manager.connect(tab, server, cx),
                    (Some(_), None) => {}
                    (None, server) => manager.prefer_server(account, server, cx),
                })
                .ok();
            })
        };
        let more = {
            let this = cx.weak_entity();
            let target = account.clone();
            DropdownMenu::new("account-more")
                .align(Align::End)
                .trigger(
                    Button::icon(
                        "account-more-trigger",
                        Icon::Ellipsis,
                        "More account actions",
                    )
                    .variant(Variant::Ghost)
                    .size(Size::Small),
                )
                .items(move |_, cx| {
                    let edit = {
                        let (this, target) = (this.clone(), target.clone());
                        MenuItem::action("Edit account…", move |_, cx| {
                            this.update(cx, |manager, cx| manager.edit(Some(&target), cx))
                                .ok();
                        })
                    };
                    let blocked = super::busy(&target.id(), "removing it", cx);
                    let mut remove = {
                        let (this, target) = (this.clone(), target.clone());
                        MenuItem::action("Remove account…", move |_, cx| {
                            this.update(cx, |manager, cx| {
                                manager.ask(
                                    Ask::Remove {
                                        account: target.clone(),
                                    },
                                    cx,
                                )
                            })
                            .ok();
                        })
                        .danger()
                    };
                    if let Some(blocked) = blocked {
                        remove = remove.disabled(true).description(blocked);
                    }
                    vec![edit, MenuItem::separator(), remove]
                })
        };
        let launch_target = account.clone();
        let stop_target = account.clone();
        let restart_target = account.clone();
        let close_target = account.clone();
        let run_target = id.clone();
        let actions =
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap(theme.space(1.0))
                .when(!open && fix_in_bar != Some(Fix::TryAgain), |bar| {
                    bar.child(
                        action("account-launch", "Launch")
                            .variant(Variant::Outline)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.launch(vec![launch_target.clone()], cx)
                            })),
                    )
                })
                .child(
                    action("account-run", "Run…")
                        .variant(Variant::Outline)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_run(vec![run_target.clone()], cx)
                        })),
                )
                .when(can_stop, |bar| {
                    bar.child(action("account-stop", "Stop").on_click(
                        cx.listener(move |this, _, _, cx| this.stop(vec![stop_target.clone()], cx)),
                    ))
                })
                .when(can_restart && fix_in_bar != Some(Fix::Restart), |bar| {
                    bar.child(action("account-restart", "Restart").on_click(
                        cx.listener(move |this, _, _, cx| this.restart(&restart_target, cx)),
                    ))
                })
                .when(fix_in_bar != Some(Fix::Connect), |bar| {
                    bar.child(self.server_menu(
                        "account-server",
                        "Server",
                        current_server.as_deref(),
                        server_pick,
                        Variant::Ghost,
                        cx,
                    ))
                })
                .when(open && fix_in_bar != Some(Fix::CloseTab), |bar| {
                    bar.child(action("account-close", "Close").on_click(cx.listener(
                        move |this, _, _, cx| this.close(vec![close_target.clone()], cx),
                    )))
                })
                .child(div().flex_1())
                .child(more);
        let card = blocker
            .as_ref()
            .map(|blocker| self.blocker_card(account, blocker, tab, theme, cx));
        let queue = tab.and_then(|tab| self.queue_strip(account, tab, theme, cx));
        div()
            .id("account-page")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .min_h_full()
                    .child(
                        v_flex()
                            .flex_none()
                            .gap(theme.space(3.0))
                            .px(theme.space(4.0))
                            .pt(theme.space(2.0))
                            .pb(theme.space(3.0))
                            .child(h_flex().child(crumb))
                            .child(header)
                            .child(actions)
                            .children(card)
                            .children(queue),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(240.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .child(self.log.clone()),
                    ),
            )
            .into_any_element()
    }
}

fn waiting_range(queue: &[QueuedJobSummary]) -> std::ops::Range<usize> {
    let start = queue
        .iter()
        .rposition(|job| job.phase != ScriptPhase::Queued)
        .map_or(0, |at| at + 1);
    start..queue.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(phase: ScriptPhase) -> QueuedJobSummary {
        QueuedJobSummary {
            id: QueuedJobId::next(),
            script: "daily.ts".into(),
            script_name: "Daily".into(),
            phase,
            took: None,
            frozen: false,
        }
    }

    #[test]
    fn only_entries_after_the_underway_one_count_as_waiting() {
        let queue = [
            job(ScriptPhase::Finished),
            job(ScriptPhase::Running),
            job(ScriptPhase::Queued),
            job(ScriptPhase::Queued),
        ];
        assert_eq!(waiting_range(&queue), 2..4);
        assert_eq!(waiting_range(&queue[..2]), 2..2);
        assert_eq!(waiting_range(&[job(ScriptPhase::Queued)]), 0..1);
    }
}
