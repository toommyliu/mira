use std::{collections::HashMap, path::PathBuf, time::Duration};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use mira_ui::{
    StyledExt as _, Theme, h_flex,
    primitives::{
        Button, Checkbox, CheckedState, Dialog, Scrollbar, Select,
        button::{Size, Variant},
    },
    v_flex,
};
use uuid::Uuid;

use super::{
    Closing, Manager, Topic, join_names,
    picker::{self, Picker},
    refusal, with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    fleet::commands::{
        self, Attention, PresetSummary, RunInputs, RunMode, ScriptInputsSnapshot, ScriptRef,
        ScriptTarget, TabRefusal,
    },
    script_inputs::{self, Declared, Meta, Values},
    tabs::{
        presence::{Login, MemberStatus, Presence},
        script_catalog,
    },
    windows::{
        file_panel,
        inputs_form::{self, InputsForm},
        scripts::home_relative,
    },
};

const WIDTH: gpui::Pixels = px(720.0);
const PICKER_WIDTH: gpui::Pixels = px(260.0);

const PRESET_GONE: &str = "That preset is no longer saved. Choose another one, then run again.";
const SAVED_INPUTS_UNREADABLE: &str = "Saved inputs couldn't be read. Recover them in Scripts.";
const INSPECT_AFTER: Duration = Duration::from_millis(120);

pub(super) struct RunDialog {
    pub(super) open: bool,
    pub(super) picker: Picker,
    pub(super) script: Option<PathBuf>,
    pub(super) accounts: Vec<AccountId>,
    pub(super) targets: Vec<AccountId>,
    pub(super) inputs: Inputs,
    scroll: ScrollHandle,
}

pub(super) enum Inputs {
    Unchosen,
    Reading {
        _inspect: Task<()>,
    },
    Ready {
        presets: Vec<PresetSummary>,
        preset: Option<Uuid>,
        form: Option<Entity<InputsForm>>,
        initial: Option<Values>,
        _edits: Option<Subscription>,
    },
    Broken(SharedString),
    Unreadable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Submit {
    Run,
    Queue,
}

#[derive(Clone, Copy)]
enum Pick {
    Idle,
    Online,
    All,
}

enum Chosen {
    Saved,
    Preset(Uuid),
    Overrides(Values),
}

fn queue_failures(script: &str, failed: Vec<(String, TabRefusal)>) -> String {
    let mut reasons: Vec<(&'static str, Vec<String>)> = Vec::new();
    for (name, refused) in failed {
        let reason = refusal(&refused);
        match reasons.iter_mut().find(|(said, _)| *said == reason) {
            Some((_, names)) => names.push(name),
            None => reasons.push((reason, vec![name])),
        }
    }
    let names: Vec<String> = reasons
        .iter()
        .flat_map(|(_, names)| names.iter().cloned())
        .collect();
    let mut text = format!(
        "Couldn't add {script} to the queue on {}.",
        join_names(&names)
    );
    match reasons.as_slice() {
        [(reason, _)] => text.push_str(&format!(" {reason}")),
        many => {
            for (reason, names) in many {
                text.push_str(&format!(" {}: {reason}", join_names(names)));
            }
        }
    }
    text
}

impl Manager {
    pub(super) fn open_run(&mut self, targets: Vec<AccountId>, cx: &mut Context<Self>) {
        self.releases.remove(&Closing::Run);
        let script = self.recent_scripts(cx).into_iter().next();
        let mut accounts: Vec<AccountId> =
            self.scope_accounts(cx).iter().map(Account::id).collect();
        if targets.iter().any(|target| !accounts.contains(target)) {
            accounts = AccountsStore::read(cx)
                .accounts()
                .iter()
                .map(Account::id)
                .collect();
        }
        self.run = Some(RunDialog {
            open: true,
            picker: Picker::new(None, cx),
            script: None,
            accounts,
            targets,
            inputs: Inputs::Unchosen,
            scroll: ScrollHandle::new(),
        });
        if let Some(script) = script.filter(|script| script.exists()) {
            self.pick_run_script(script, false, cx);
        }
        cx.notify();
    }

    pub(super) fn close_run(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.run {
            run.open = false;
            cx.notify();
            self.release_closed(Closing::Run, cx, |this| {
                this.run.take_if(|run| !run.open);
            });
        }
    }

    pub(super) fn pick_run_script(&mut self, script: PathBuf, later: bool, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        run.picker.selected = Some(script.clone());
        if run.script.as_ref() == Some(&script)
            && matches!(run.inputs, Inputs::Reading { .. } | Inputs::Ready { .. })
        {
            return cx.notify();
        }
        run.script = Some(script.clone());
        let reading = cx.spawn(async move |this, cx| {
            if later {
                cx.background_executor().timer(INSPECT_AFTER).await;
            }
            let snapshot = commands::inspect_script_inputs(script.clone(), cx).await;
            let _ = this.update(cx, |this, cx| {
                let Some(run) = this.run.as_mut().filter(|run| {
                    run.script.as_ref() == Some(&script)
                        && matches!(run.inputs, Inputs::Reading { .. })
                }) else {
                    return;
                };
                run.inputs = match snapshot {
                    ScriptInputsSnapshot::TypeScript {
                        definition,
                        presets,
                        mut current,
                        defaults,
                    } => {
                        let form = definition.clone().map(|definition| {
                            for (key, value) in defaults {
                                current.entry(key).or_insert(value);
                            }
                            let read = Ok(Declared {
                                meta: Meta::default(),
                                inputs: Ok(Some(definition)),
                            });
                            let file = inputs_form::ScriptFile::new(&script, None);
                            cx.new(|cx| InputsForm::queued(Some(file), &current, read, None, cx))
                        });
                        let initial = form.as_ref().and_then(|form| form.read(cx).edited());
                        let edits = form
                            .as_ref()
                            .map(|form| cx.observe(form, |_, _, cx| cx.notify()));
                        Inputs::Ready {
                            presets,
                            preset: None,
                            form,
                            initial,
                            _edits: edits,
                        }
                    }
                    ScriptInputsSnapshot::Skua { presets } => Inputs::Ready {
                        presets,
                        preset: None,
                        form: None,
                        initial: None,
                        _edits: None,
                    },
                    ScriptInputsSnapshot::Broken(message) => Inputs::Broken(message.into()),
                    ScriptInputsSnapshot::Unreadable => Inputs::Unreadable,
                };
                cx.notify();
            });
        });
        run.inputs = Inputs::Reading { _inspect: reading };
        cx.notify();
    }

    fn choose_run_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.pick_run_script(script, false, cx));
        })
        .detach();
    }

    fn toggle_target(&mut self, id: AccountId, on: bool, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        run.targets.retain(|target| *target != id);
        if on {
            run.targets.push(id);
        }
        cx.notify();
    }

    fn run_accounts(&self, run: &RunDialog, cx: &gpui::App) -> Vec<Account> {
        AccountsStore::read(cx).named(&run.accounts)
    }

    fn pick_targets(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let Some(run) = &self.run else {
            return;
        };
        let fleet = self.fleet.read(cx).snapshot().clone();
        let targets = self
            .run_accounts(run, cx)
            .iter()
            .map(Account::id)
            .filter(|id| match pick {
                Pick::All => true,
                Pick::Online => fleet
                    .presence(id)
                    .and_then(Presence::live)
                    .is_some_and(|summary| summary.login == Login::Online),
                Pick::Idle => fleet
                    .accounts
                    .get(id)
                    .is_some_and(|member| member.status == MemberStatus::Idle),
            })
            .collect();
        if let Some(run) = &mut self.run {
            run.targets = targets;
        }
        cx.notify();
    }

    fn chosen_inputs(&self, cx: &gpui::App) -> Option<Chosen> {
        let run = self.run.as_ref()?;
        Some(match &run.inputs {
            Inputs::Ready {
                preset: Some(id), ..
            } => Chosen::Preset(*id),
            Inputs::Ready {
                form: Some(form),
                initial,
                ..
            } => {
                let values = form.read(cx).edited()?;
                if initial.as_ref() == Some(&values) {
                    Chosen::Saved
                } else {
                    Chosen::Overrides(values)
                }
            }
            Inputs::Ready { form: None, .. } => Chosen::Saved,
            Inputs::Unchosen | Inputs::Reading { .. } | Inputs::Broken(_) | Inputs::Unreadable => {
                return None;
            }
        })
    }

    fn chosen_targets(&self, run: &RunDialog) -> Vec<AccountId> {
        run.targets
            .iter()
            .filter(|target| run.accounts.contains(target))
            .cloned()
            .collect()
    }

    fn blocked_run(&self, cx: &gpui::App) -> Option<&'static str> {
        let run = self.run.as_ref()?;
        match &run.inputs {
            Inputs::Unchosen => return Some("Choose a script to run."),
            Inputs::Reading { .. } => return Some("Reading the script's inputs…"),
            Inputs::Broken(_) => return Some("This script has an error. Open it in Scripts."),
            Inputs::Unreadable => return Some(SAVED_INPUTS_UNREADABLE),
            Inputs::Ready { .. } => {}
        }
        if self.chosen_inputs(cx).is_none() {
            return Some("Fix the inputs marked in red.");
        }
        AccountsStore::read(cx)
            .named(&self.chosen_targets(run))
            .is_empty()
            .then_some("Choose at least one account.")
    }

    pub(super) fn submit_run(&mut self, submit: Submit, cx: &mut Context<Self>) {
        if self.blocked_run(cx).is_some() {
            return;
        }
        let Some(inputs) = self.chosen_inputs(cx) else {
            return;
        };
        let Some(run) = self.run.as_ref().filter(|run| run.open) else {
            return;
        };
        let Some(script) = run.script.clone() else {
            return;
        };
        let targets = AccountsStore::read(cx).named(&self.chosen_targets(run));
        self.close_run(cx);
        let ids = targets.iter().map(Account::id).collect();
        match (submit, inputs) {
            (Submit::Run, Chosen::Saved) => {
                self.run_checked(ids, script, RunInputs::Current, HashMap::new(), cx)
            }
            (Submit::Run, Chosen::Preset(id)) => {
                if script_inputs::for_launch(&script, cx)
                    .and_then(|inputs| inputs.preset(id))
                    .is_none()
                {
                    return self.refuse(PRESET_GONE, cx);
                }
                self.run_checked(ids, script, RunInputs::Preset(id), HashMap::new(), cx)
            }
            (Submit::Run, Chosen::Overrides(values)) => {
                let inputs = RunInputs::Overrides(values);
                self.run_checked(ids, script, inputs, HashMap::new(), cx)
            }
            (Submit::Queue, inputs) => self.enqueue(targets, script, inputs, cx),
        }
        cx.notify();
    }

    fn enqueue(
        &mut self,
        targets: Vec<Account>,
        script: PathBuf,
        inputs: Chosen,
        cx: &mut Context<Self>,
    ) {
        self.remember(&script, cx);
        self.settle(Topic::Actions);
        let name = script_catalog::name(&script, cx);
        let queued: Vec<_> = targets
            .into_iter()
            .map(|account| {
                let inputs = match &inputs {
                    Chosen::Saved => RunInputs::Current,
                    Chosen::Preset(id) => RunInputs::Preset(*id),
                    Chosen::Overrides(values) => RunInputs::Overrides(values.clone()),
                };
                let script = ScriptRef::Path(script.clone());
                let target = ScriptTarget::Account(account.id(), Attention::Background);
                cx.spawn(async move |_, cx| {
                    let done = commands::run_script(target, RunMode::Enqueue, script, inputs, cx);
                    (account.name, done.await)
                })
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let failed: Vec<(String, TabRefusal)> = futures::future::join_all(queued)
                .await
                .into_iter()
                .filter_map(|(name, done)| Some((name, done.err()?)))
                .collect();
            if failed.is_empty() {
                return;
            }
            let text = queue_failures(&name, failed);
            this.update(cx, |this, cx| this.refuse(text, cx)).ok();
        })
        .detach();
    }

    fn set_preset(&mut self, preset: Option<Uuid>, cx: &mut Context<Self>) {
        if let Some(RunDialog {
            inputs: Inputs::Ready { preset: chosen, .. },
            ..
        }) = &mut self.run
        {
            *chosen = preset;
            cx.notify();
        }
    }

    fn run_detail(&self, run: &RunDialog, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let script = run
            .script
            .as_ref()
            .map(|script| self.script_detail(script, run, theme, cx))
            .unwrap_or_default();
        v_flex()
            .gap(theme.space(3.0))
            .children(script)
            .child(self.targets(run, theme, cx))
            .into_any_element()
    }

    fn script_detail(
        &self,
        script: &std::path::Path,
        run: &RunDialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let typography = theme.typography;
        let label = |text: &'static str| {
            div()
                .text_caption(typography)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let entry = picker::about(script, cx);
        let name = entry.as_ref().map_or_else(
            || script_catalog::name(script, cx),
            |entry| entry.name.clone(),
        );
        let tags = entry.as_ref().map(|entry| entry.tags.join(" · "));
        let about = v_flex()
            .gap(theme.space(0.5))
            .child(div().text_heading(typography).truncate().child(name))
            .child(
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(home_relative(script)),
            )
            .children(
                entry
                    .as_ref()
                    .and_then(|entry| entry.description.clone())
                    .map(|description| div().text_color(theme.foreground).child(description)),
            )
            .children(tags.filter(|tags| !tags.is_empty()).map(|tags| {
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(tags)
            }));
        let inputs: Vec<AnyElement> = match &run.inputs {
            Inputs::Unchosen => Vec::new(),
            Inputs::Reading { .. } => vec![
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child("Reading inputs…")
                    .into_any_element(),
            ],
            Inputs::Broken(message) => vec![
                mira_ui::primitives::Alert::new(
                    "run-broken",
                    mira_ui::Tone::Danger,
                    "This script has an error",
                )
                .body(message.clone())
                .into_any_element(),
            ],
            Inputs::Unreadable => vec![
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(
                        "Mira couldn't read the saved inputs for this script. Open Scripts to \
                         recover them, then run it.",
                    )
                    .into_any_element(),
            ],
            Inputs::Ready {
                presets,
                preset,
                form,
                ..
            } => {
                let mut shown = Vec::new();
                if !presets.is_empty() {
                    let ids: Vec<Option<Uuid>> = std::iter::once(None)
                        .chain(presets.iter().map(|preset| Some(preset.id)))
                        .collect();
                    let options: Vec<SharedString> = std::iter::once("Saved values".into())
                        .chain(presets.iter().map(|preset| preset.name.clone().into()))
                        .collect();
                    let selected = ids.iter().position(|id| id == preset);
                    shown.push(
                        v_flex()
                            .gap(theme.space(1.0))
                            .child(label("Preset"))
                            .child(
                                Select::new("run-preset", "Preset", options, selected)
                                    .full_width()
                                    .on_select(with(cx, move |this, index: usize, cx| {
                                        this.set_preset(ids[index], cx)
                                    })),
                            )
                            .into_any_element(),
                    );
                }
                if let (Some(form), None) = (form, preset) {
                    shown.push(label("Inputs").into_any_element());
                    shown.extend(inputs_form::elements(form, theme, cx));
                    shown.push(
                        div()
                            .text_caption(typography)
                            .text_color(theme.muted_foreground)
                            .child("Values apply to this run only.")
                            .into_any_element(),
                    );
                }
                shown
            }
        };
        std::iter::once(about.into_any_element())
            .chain(inputs)
            .collect()
    }

    fn targets(&self, run: &RunDialog, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let typography = theme.typography;
        let label = |text: &'static str| {
            div()
                .text_caption(typography)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let fleet = self.fleet.read(cx).snapshot().clone();
        let accounts = self.run_accounts(run, cx);
        let quick = |id: &'static str, text: &'static str, pick: Pick| {
            Button::new(id, text)
                .variant(Variant::Ghost)
                .size(Size::XSmall)
                .on_click(cx.listener(move |this, _, _, cx| this.pick_targets(pick, cx)))
        };
        let targets = v_flex()
            .gap(theme.space(1.0))
            .child(
                h_flex()
                    .gap(theme.space(1.0))
                    .child(label("Accounts"))
                    .child(div().flex_1())
                    .child(quick("run-pick-idle", "Idle", Pick::Idle))
                    .child(quick("run-pick-online", "Online", Pick::Online))
                    .child(quick("run-pick-all", "All", Pick::All)),
            )
            .children(accounts.iter().map(|account| {
                let id = account.id();
                let on = run.targets.contains(&id);
                let state = fleet
                    .accounts
                    .get(&id)
                    .map_or("Not open", |member| member.status.label());
                h_flex()
                    .min_w_0()
                    .gap(theme.space(2.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            Checkbox::new(
                                SharedString::from(format!("run-target-{}", account.username)),
                                account.name.clone(),
                                if on {
                                    CheckedState::Checked
                                } else {
                                    CheckedState::Unchecked
                                },
                            )
                            .on_toggle(with(cx, move |this, on: bool, cx| {
                                this.toggle_target(id.clone(), on, cx)
                            })),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_caption(typography)
                            .text_color(theme.muted_foreground)
                            .child(state),
                    )
            }));
        targets.into_any_element()
    }

    pub(super) fn run_dialog(
        &self,
        run: &RunDialog,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let height = (window.viewport_size().height - px(220.0)).clamp(px(180.0), px(420.0));
        let picker = self.picker(
            &run.picker,
            "run-scripts",
            theme,
            |this| this.run.as_mut().map(|run| &mut run.picker),
            |this, path, via, _, cx| {
                if via == picker::Via::Enter
                    && this.run.as_ref().is_some_and(|run| {
                        run.script.as_ref() == Some(&path)
                            && !matches!(run.inputs, Inputs::Reading { .. })
                    })
                {
                    return this.submit_run(Submit::Run, cx);
                }
                this.pick_run_script(path, via == picker::Via::Arrow, cx)
            },
            cx,
        );
        let detail = self.run_detail(run, theme, cx);
        let blocked = self.blocked_run(cx);
        let count = AccountsStore::read(cx)
            .named(&self.chosen_targets(run))
            .len();
        let body = h_flex()
            .h(height)
            .items_start()
            .gap(theme.space(4.0))
            .child(div().w(PICKER_WIDTH).h_full().flex_none().child(picker))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("run-detail")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&run.scroll)
                            .pr(theme.space(3.0))
                            .child(detail),
                    )
                    .child(Scrollbar::new("run-detail-scrollbar", run.scroll.clone())),
            );
        let reason = blocked.map(|reason| {
            div()
                .debug_selector(|| "run-blocked".into())
                .min_w_0()
                .truncate()
                .text_caption(theme.typography)
                .text_color(theme.muted_foreground)
                .child(reason)
        });
        let run_label = match count {
            0 | 1 => "Run".to_owned(),
            count => format!("Run on {count} accounts"),
        };
        let close = cx.listener(|this, _: &(), _, cx| this.close_run(cx));
        Dialog::new("run-script", run.open, "Run a script")
            .width(WIDTH)
            .body(body)
            .footer_start_slot(
                h_flex()
                    .min_w_0()
                    .gap(theme.space(3.0))
                    .child(
                        Button::new("run-browse", "Browse file…")
                            .variant(Variant::Ghost)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_run_file(window, cx)),
                            ),
                    )
                    .children(reason),
            )
            .action(
                Button::new("run-queue", "Add to queue")
                    .variant(Variant::Outline)
                    .disabled(blocked.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.submit_run(Submit::Queue, cx))),
            )
            .action(
                Button::new("run-now", run_label)
                    .variant(Variant::Primary)
                    .disabled(blocked.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.submit_run(Submit::Run, cx))),
            )
            .on_close(move |window, cx| close(&(), window, cx))
    }
}
