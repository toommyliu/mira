use std::path::PathBuf;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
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
    Manager, Topic,
    picker::{self, Picker},
    refusal, with,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    fleet::commands::{
        self, Attention, PresetSummary, RunInputs, RunMode, ScriptInputsSnapshot, ScriptRef,
        ScriptTarget,
    },
    script_inputs::{Declared, Meta},
    tabs::{presence::Presence, script_catalog},
    windows::{
        file_panel,
        inputs_form::{self, InputsForm},
        scripts::home_relative,
    },
};

const WIDTH: gpui::Pixels = px(720.0);
const PICKER_WIDTH: gpui::Pixels = px(260.0);

pub(super) struct RunDialog {
    pub(super) open: bool,
    pub(super) picker: Picker,
    pub(super) targets: Vec<AccountId>,
    pub(super) inputs: Inputs,
    scroll: ScrollHandle,
}

pub(super) enum Inputs {
    Unchosen,
    Reading,
    Ready {
        presets: Vec<PresetSummary>,
        preset: Option<Uuid>,
        form: Option<Entity<InputsForm>>,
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
    Overrides(crate::script_inputs::Values),
}

impl Manager {
    pub(super) fn open_run(&mut self, targets: Vec<AccountId>, cx: &mut Context<Self>) {
        let script = self.recent_scripts(cx).into_iter().next();
        self.run = Some(RunDialog {
            open: true,
            picker: Picker::new(None, cx),
            targets,
            inputs: Inputs::Unchosen,
            scroll: ScrollHandle::new(),
        });
        if let Some(script) = script.filter(|script| script.exists()) {
            self.pick_run_script(script, cx);
        }
        cx.notify();
    }

    pub(super) fn close_run(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.run {
            run.open = false;
            cx.notify();
        }
    }

    pub(super) fn pick_run_script(&mut self, script: PathBuf, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        run.picker.selected = Some(script.clone());
        run.inputs = Inputs::Reading;
        cx.spawn(async move |this, cx| {
            let snapshot = commands::inspect_script_inputs(script.clone(), cx).await;
            this.update(cx, |this, cx| {
                let Some(run) = this
                    .run
                    .as_mut()
                    .filter(|run| run.picker.selected.as_ref() == Some(&script))
                else {
                    return;
                };
                run.inputs = match snapshot {
                    ScriptInputsSnapshot::TypeScript {
                        definition,
                        presets,
                        mut current,
                        defaults,
                    } => {
                        let form = definition.map(|definition| {
                            for (key, value) in defaults {
                                current.entry(key).or_insert(value);
                            }
                            let read = Ok(Declared {
                                meta: Meta::default(),
                                inputs: Ok(Some(definition)),
                            });
                            cx.new(|cx| InputsForm::queued(None, &current, read, None, cx))
                        });
                        let edits = form
                            .as_ref()
                            .map(|form| cx.observe(form, |_, _, cx| cx.notify()));
                        Inputs::Ready {
                            presets,
                            preset: None,
                            form,
                            _edits: edits,
                        }
                    }
                    ScriptInputsSnapshot::Skua { presets } => Inputs::Ready {
                        presets,
                        preset: None,
                        form: None,
                        _edits: None,
                    },
                    ScriptInputsSnapshot::Broken(message) => Inputs::Broken(message.into()),
                    ScriptInputsSnapshot::Unreadable => Inputs::Unreadable,
                };
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn choose_run_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.pick_run_script(script, cx));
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

    fn pick_targets(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let fleet = self.fleet.read(cx).snapshot().clone();
        let targets = self
            .scope_accounts(cx)
            .iter()
            .map(Account::id)
            .filter(|id| {
                let presence = fleet.presence(id);
                match pick {
                    Pick::All => true,
                    Pick::Online => presence.is_some_and(Presence::opened),
                    Pick::Idle => presence.is_some_and(|presence| {
                        presence.opened() && !presence.mid_run() && presence.queued().is_none()
                    }),
                }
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
                form: Some(form), ..
            } if form.read(cx).holds_edits() => Chosen::Overrides(form.read(cx).edited()?),
            Inputs::Ready { .. } | Inputs::Unreadable => Chosen::Saved,
            Inputs::Unchosen | Inputs::Reading | Inputs::Broken(_) => return None,
        })
    }

    fn blocked_run(&self, cx: &gpui::App) -> Option<&'static str> {
        let run = self.run.as_ref()?;
        if run.picker.selected.is_none() {
            return Some("Choose a script to run.");
        }
        match &run.inputs {
            Inputs::Reading => return Some("Reading the script's inputs…"),
            Inputs::Broken(_) => return Some("This script has an error. Open it in Scripts."),
            _ => {}
        }
        if self.chosen_inputs(cx).is_none() {
            return Some("Fix the inputs marked in red.");
        }
        run.targets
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
        let Some(run) = &mut self.run else {
            return;
        };
        let Some(script) = run.picker.selected.clone() else {
            return;
        };
        run.open = false;
        let targets = AccountsStore::read(cx).named(&run.targets);
        if let (Submit::Run, Chosen::Saved) = (submit, &inputs) {
            self.run(targets, script, cx);
            cx.notify();
            return;
        }
        self.remember(&script, cx);
        self.settle(Topic::Actions);
        let (mode, attention) = match submit {
            Submit::Run => (RunMode::Run, Attention::Front),
            Submit::Queue => (RunMode::Enqueue, Attention::Background),
        };
        for account in targets {
            let inputs = match &inputs {
                Chosen::Saved => RunInputs::Current,
                Chosen::Preset(id) => RunInputs::Preset(*id),
                Chosen::Overrides(values) => RunInputs::Overrides(values.clone()),
            };
            let script = script.clone();
            cx.spawn(async move |this, cx| {
                let target = ScriptTarget::Account(account.id(), attention);
                let done =
                    commands::run_script(target, mode, ScriptRef::Path(script), inputs, cx).await;
                if let Err(refused) = done {
                    let text = format!("Couldn't run on {}. {}", account.name, refusal(&refused));
                    let _ = this.update(cx, |this, cx| this.refuse(text, cx));
                }
            })
            .detach();
        }
        cx.notify();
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
            .picker
            .selected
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
            Inputs::Reading => vec![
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
                        "Mira couldn't read this script's inputs. It runs with its saved values.",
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
        let accounts = self.scope_accounts(cx);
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
            |this, path, _, cx| this.pick_run_script(path, cx),
            cx,
        );
        let detail = self.run_detail(run, theme, cx);
        let blocked = self.blocked_run(cx);
        let count = run.targets.len();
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
