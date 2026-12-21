use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, PointerCursor as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Align, Button, DropdownMenu, Icon, Input, InputEvent, MenuItem,
        button::{Size, Variant},
        small_icon,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Manager, PickServer, Topic,
    blocker::{Blocker, Fix},
    tab_of,
    view::server_items,
};
use crate::{
    accounts::{Account, AccountId},
    fleet::{
        commands::{
            self, RunInputs, RunMode, ScriptInputsSnapshot, ScriptRef, ScriptTarget,
            ServerSelection,
        },
        servers::ServerDirectory,
        view::FleetSnapshot,
    },
    script_inputs::{Declared, Meta},
    scripting::{DialogId, DialogRequest},
    tabs::{
        access::TabSummary,
        dialogs::{ActiveDialog, DialogReply},
        jobs::ScriptPhase,
        presence::{Login, Presence},
        queue::QueuedJobId,
        script_catalog,
    },
    windows::{
        account_card::{CardJob, card},
        inputs_form::{self, InputsForm},
        script_dialog::{Content, Responses},
    },
};

pub(super) struct Answer {
    dialog: DialogId,
    pub(super) text: Entity<Input>,
    _submit: Subscription,
}

pub(super) struct InputsFix {
    account: AccountId,
    script: PathBuf,
    state: FixState,
}

enum FixState {
    Reading,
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
        let blocker = fleet
            .presence(&id)
            .and_then(|presence| Blocker::of(presence, tab_of(fleet, &id)));
        match &blocker {
            Some(Blocker::Prompt(Some(dialog))) => self.ask_for(dialog, cx),
            _ => self.answer = None,
        }
        match blocker {
            Some(Blocker::MissingInput(script)) => {
                if self
                    .fix
                    .as_ref()
                    .is_none_or(|fix| fix.account != id || fix.script != script)
                {
                    self.load_fix(id, script, cx);
                }
            }
            _ => self.fix = None,
        }
    }

    fn ask_for(&mut self, dialog: &ActiveDialog, cx: &mut Context<Self>) {
        let DialogRequest::Prompt {
            default,
            placeholder,
            ..
        } = &dialog.request
        else {
            self.answer = None;
            return;
        };
        if self
            .answer
            .as_ref()
            .is_some_and(|answer| answer.dialog == dialog.reply_id)
        {
            return;
        }
        let (default, placeholder) = (default.clone(), placeholder.clone());
        let text = cx.new(|cx| {
            let mut input = Input::new("Answer", cx);
            if let Some(placeholder) = placeholder {
                input = input.placeholder(placeholder);
            }
            input.set_text(default.unwrap_or_default(), cx);
            input
        });
        let submit = cx.subscribe(&text, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Submitted) {
                this.answer_prompt(true, cx);
            }
        });
        self.answer = Some(Answer {
            dialog: dialog.reply_id,
            text,
            _submit: submit,
        });
    }

    fn load_fix(&mut self, account: AccountId, script: PathBuf, cx: &mut Context<Self>) {
        self.fix = Some(InputsFix {
            account,
            script: script.clone(),
            state: FixState::Reading,
        });
        cx.spawn(async move |this, cx| {
            let snapshot = commands::inspect_script_inputs(script.clone(), cx).await;
            this.update(cx, |this, cx| {
                let Some(fix) = this.fix.as_mut().filter(|fix| fix.script == script) else {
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
                        let form = cx.new(|cx| InputsForm::queued(None, &current, read, None, cx));
                        let edits = cx.observe(&form, |_, _, cx| cx.notify());
                        FixState::Ready {
                            form,
                            _edits: edits,
                        }
                    }
                    ScriptInputsSnapshot::TypeScript { .. } | ScriptInputsSnapshot::Skua { .. } => {
                        FixState::Plain
                    }
                    ScriptInputsSnapshot::Broken(message) => FixState::Broken(message.into()),
                    ScriptInputsSnapshot::Unreadable => FixState::Unreadable,
                };
                cx.notify();
            })
        })
        .detach();
    }

    fn shown_tab(&self, cx: &App) -> Option<(u64, Option<Arc<ActiveDialog>>)> {
        let id = self.page.account()?;
        let fleet = self.fleet.read(cx).snapshot();
        let tab = tab_of(fleet, id)?;
        Some((tab.id.number(), tab.active_dialog.clone()))
    }

    fn reply(&mut self, reply: DialogReply, cx: &mut Context<Self>) {
        let Some((tab, Some(dialog))) = self.shown_tab(cx) else {
            return;
        };
        let done = commands::reply_dialog(tab, dialog.reply_id, reply, cx);
        self.command(done, cx);
    }

    fn answer_prompt(&mut self, accept: bool, cx: &mut Context<Self>) {
        let reply = match (accept, &self.answer) {
            (false, _) => DialogReply::Cancel,
            (true, Some(answer)) => DialogReply::Accept {
                text: Some(answer.text.read(cx).text().to_owned()),
            },
            (true, None) => DialogReply::Accept { text: None },
        };
        self.reply(reply, cx);
    }

    fn submit_fix(&mut self, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.shown_tab(cx) else {
            return;
        };
        let Some(InputsFix {
            script,
            state: FixState::Ready { form, .. },
            ..
        }) = &self.fix
        else {
            return;
        };
        let Some(values) = form.read(cx).edited() else {
            return;
        };
        let script = script.clone();
        cx.spawn(async move |this, cx| {
            let done = commands::run_script(
                ScriptTarget::Tab(tab),
                RunMode::Replace,
                ScriptRef::Path(script),
                RunInputs::Overrides(values),
                cx,
            )
            .await;
            this.update(cx, |this, cx| this.command(done, cx))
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
        let Some((tab, _)) = self.shown_tab(cx) else {
            return;
        };
        let done = command(tab, cx);
        self.command(done, cx);
    }

    fn move_queued(&mut self, id: QueuedJobId, to: usize, cx: &mut Context<Self>) {
        self.queue_cursor = Some(id);
        self.queue_command(|tab, cx| commands::move_queued(tab, id, to, cx), cx);
    }

    pub(super) fn step_queued(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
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
    ) -> AnyElement {
        let fix = blocker.fix();
        let id = SharedString::from(format!("fix-{}", account.username));
        if fix == Fix::Connect {
            let Some(tab) = tab.map(|tab| tab.id.number()) else {
                return div().into_any_element();
            };
            let this = cx.weak_entity();
            let pick: PickServer = Rc::new(move |server, _, cx| {
                if let Some(server) = server {
                    this.update(cx, |manager, cx| manager.connect(tab, server, cx))
                        .ok();
                }
            });
            return self
                .server_menu(id, fix.label(), None, pick, variant, cx)
                .into_any_element();
        }
        let target = account.clone();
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
            .into_any_element()
    }

    pub(super) fn needs_row(
        &self,
        account: &Account,
        blocker: &Blocker,
        tab: Option<&TabSummary>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typography = theme.typography;
        let (ink, ..) = theme.tone(blocker.tone());
        let detail = blocker.detail(|path| script_catalog::name(path, cx));
        let id = account.id();
        let selector = format!("needs-{}", account.username);
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::Row)
            .aria_label(format!("{}, {}", account.name, blocker.label()))
            .min_w_0()
            .h(px(40.0))
            .gap(theme.space(3.0))
            .px(theme.space(3.0))
            .pointer_cursor(theme)
            .hover(|row| row.bg(theme.secondary.opacity(0.5)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_page(id.clone(), cx)))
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
                    .child(self.fix_button(account, blocker, tab, Variant::Outline, cx)),
            )
            .into_any_element()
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
        let mut controls: Vec<AnyElement> = Vec::new();
        let mut body: Vec<AnyElement> = Vec::new();
        match blocker {
            Blocker::Prompt(Some(dialog)) => {
                let script = script_catalog::name(&dialog.script, cx);
                let content = Content::of(&dialog.request, &script);
                body.push(
                    div()
                        .text_color(theme.foreground)
                        .child(content.message.clone())
                        .into_any_element(),
                );
                if let Some(answer) = &self.answer {
                    body.push(answer.text.clone().into_any_element());
                }
                match content.responses {
                    Responses::Answer { cancel, accept } => {
                        if let Some(cancel) = cancel {
                            controls.push(
                                Button::new("prompt-cancel", cancel)
                                    .size(Size::Small)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.answer_prompt(false, cx)),
                                    )
                                    .into_any_element(),
                            );
                        }
                        controls.push(
                            Button::new("prompt-accept", accept)
                                .variant(Variant::Primary)
                                .size(Size::Small)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.answer_prompt(true, cx)),
                                )
                                .into_any_element(),
                        );
                    }
                    Responses::Choose(choices) => {
                        controls.extend(choices.into_iter().enumerate().map(|(at, choice)| {
                            Button::new(SharedString::from(format!("prompt-pick-{at}")), choice)
                                .size(Size::Small)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reply(DialogReply::Pick(at), cx)
                                }))
                                .into_any_element()
                        }));
                    }
                }
            }
            Blocker::MissingInput(_) => {
                body.push(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(detail.clone())
                        .into_any_element(),
                );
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
                                .disabled(form.read(cx).edited().is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.submit_fix(cx)))
                                .into_any_element(),
                        );
                    }
                    Some(FixState::Reading) | None => body.push(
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
                        let target = account.clone();
                        controls.push(
                            Button::new("fix-show", "Show in Client")
                                .variant(Variant::Primary)
                                .size(Size::Small)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_account(target.clone(), cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
            _ => {
                body.push(
                    div()
                        .text_color(theme.foreground)
                        .child(detail.clone())
                        .into_any_element(),
                );
                controls.push(self.fix_button(account, blocker, tab, Variant::Primary, cx));
            }
        }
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
                row.child(control("queue-skip", "Skip current").on_click(
                    cx.listener(|this, _, _, cx| this.queue_command(commands::skip_current, cx)),
                ))
            })
            .when(!waiting.is_empty(), |row| {
                row.child(control("queue-clear", "Clear").on_click(
                    cx.listener(|this, _, _, cx| this.queue_command(commands::clear_queue, cx)),
                ))
            });
        let row = |job: &crate::tabs::script::QueuedJobSummary, state: SharedString| {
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.queue_cursor = Some(id);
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
            .map_or(crate::tabs::presence::MemberStatus::NotOpen, |member| {
                member.status
            });
        let tab = tab_of(fleet, &id);
        let blocker = Blocker::of(&presence, tab);
        let shown = card(account, &presence, false, now);
        let open = presence.opened();
        let summary = presence.live();
        let state_ink = match status {
            crate::tabs::presence::MemberStatus::Failed => theme.destructive,
            crate::tabs::presence::MemberStatus::NeedsYou => theme.warning,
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
        let header_end = h_flex()
            .gap(theme.space(1.0))
            .child(
                Button::new("show-in-client", "Show in Client")
                    .variant(Variant::Ghost)
                    .size(Size::Small)
                    .disabled(!open)
                    .tooltip(if open {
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
        let can_stop = summary.is_some_and(|summary| summary.script.can_stop)
            || matches!(presence, Presence::Waiting(_));
        let can_restart = summary.is_some_and(|summary| summary.script.can_retry);
        let fix_in_bar = blocker.as_ref().map(Blocker::fix);
        let action = |id: &'static str, text: &'static str| {
            Button::new(id, text)
                .variant(Variant::Ghost)
                .size(Size::Small)
        };
        let this = cx.weak_entity();
        let preference = account.server.clone();
        let server_pick: PickServer = {
            let account = id.clone();
            let tab = tab
                .filter(|_| summary.is_some_and(|summary| summary.login == Login::ChooseServer))
                .map(|tab| tab.id.number());
            Rc::new(move |server, _, cx| {
                let account = account.clone();
                this.update(cx, |manager, cx| match (tab, server) {
                    (Some(tab), Some(server)) => manager.connect(tab, server, cx),
                    (_, server) => manager.prefer_server(account, server, cx),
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
                .items(move |_, _| {
                    let edit = {
                        let (this, target) = (this.clone(), target.clone());
                        MenuItem::action("Edit account…", move |_, cx| {
                            this.update(cx, |manager, cx| manager.edit(Some(&target), cx))
                                .ok();
                        })
                    };
                    let remove = {
                        let (this, target) = (this.clone(), target.clone());
                        MenuItem::action("Remove account…", move |_, cx| {
                            this.update(cx, |manager, cx| {
                                manager.ask(
                                    super::Ask::Remove {
                                        account: target.clone(),
                                    },
                                    cx,
                                )
                            })
                            .ok();
                        })
                    };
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
                        action("account-launch", "Log in")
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
                .child(self.server_menu(
                    "account-server",
                    "Server",
                    preference.as_deref(),
                    server_pick,
                    Variant::Ghost,
                    cx,
                ))
                .when(open, |bar| {
                    bar.child(action("account-close", "Close").on_click(cx.listener(
                        move |this, _, _, cx| this.close(vec![close_target.clone()], cx),
                    )))
                })
                .child(div().flex_1())
                .child(more);
        let card = blocker
            .as_ref()
            .map(|blocker| self.blocker_card(account, blocker, tab, theme, cx));
        let queue = tab.and_then(|tab| self.queue_strip(tab, theme, cx));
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

fn waiting_range(queue: &[crate::tabs::script::QueuedJobSummary]) -> std::ops::Range<usize> {
    let start = queue
        .iter()
        .rposition(|job| job.phase != ScriptPhase::Queued)
        .map_or(0, |at| at + 1);
    start..queue.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(phase: ScriptPhase) -> crate::tabs::script::QueuedJobSummary {
        crate::tabs::script::QueuedJobSummary {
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
