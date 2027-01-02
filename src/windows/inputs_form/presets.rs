use super::*;
use crate::{accounts::AccountsStore, script_inputs::MAX_PRESET_NAME};
use mira_ui::{
    ActiveTheme as _,
    primitives::{Align, Dialog, DropdownMenu, MenuItem, icon, small_icon},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetAction {
    Save,
    Rename(Uuid),
    Delete(Uuid),
    Update(Uuid),
}

struct Prompt {
    action: PresetAction,
    name: Option<Entity<Input>>,
    _watch: Option<Subscription>,
    deletion: Option<gpui::Task<()>>,
    message: Option<String>,
    blocked: bool,
}

pub(super) struct Undo {
    selection: Option<Uuid>,
    current: Values,
    drafts: Vec<FieldDraft>,
}

#[derive(Default)]
pub(super) struct State {
    prompt: Option<Prompt>,
    pub(super) undo: Option<Undo>,
}

impl InputsForm {
    fn load_preset(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(script) = self.source.current_script() else {
            return;
        };
        let Some(saved) = script_inputs::inputs(script, cx) else {
            return;
        };
        let Some(preset) = saved.preset(id).cloned() else {
            return;
        };
        let selected = saved.selected().cloned();
        let previous_selection = saved.selected_preset_id;
        let previous_current = saved.current.clone();
        let FormState::Fields {
            definition,
            drafts: fields,
            texts,
            ..
        } = &mut self.state
        else {
            return;
        };
        let discarded = selected.is_none_or(|p| drafts(definition, &p.values) != *fields);
        if previous_selection == Some(id) && !discarded {
            return;
        }
        let next = drafts(definition, &preset.values);
        let current = definition
            .resolve(&preset.values)
            .unwrap_or_else(|_| previous_current.clone());
        let previous = std::mem::replace(fields, next);
        if discarded {
            self.presets.undo = Some(Undo {
                selection: previous_selection,
                current: previous_current,
                drafts: previous,
            });
        }
        self.saved = Some(current.clone());
        show_drafts(definition, fields, texts, &self.visits, cx);
        script_inputs::edit(script, cx, |inputs| {
            inputs.current = current;
            inputs.selected_preset_id = Some(id);
        });
        self.touch(|_| true);
        cx.emit(Edited(self.edited()));
        cx.notify();
    }

    fn undo_switch(&mut self, cx: &mut Context<Self>) {
        let (Some(script), Some(undo)) = (self.source.current_script(), self.presets.undo.take())
        else {
            return;
        };
        let FormState::Fields {
            definition,
            drafts,
            texts,
            ..
        } = &mut self.state
        else {
            return;
        };
        *drafts = undo.drafts;
        self.saved = Some(undo.current.clone());
        show_drafts(definition, drafts, texts, &self.visits, cx);
        script_inputs::edit(script, cx, |inputs| {
            inputs.current = undo.current;
            inputs.selected_preset_id = undo.selection.filter(|id| inputs.preset(*id).is_some());
        });
        cx.emit(Edited(self.edited()));
        cx.notify();
    }

    fn prompt(&mut self, action: PresetAction, cx: &mut Context<Self>) {
        let Some(script) = self.source.current_script() else {
            return;
        };
        let Some(inputs) = script_inputs::inputs(script, cx) else {
            return;
        };
        let mut prompt = Prompt {
            action,
            name: None,
            _watch: None,
            deletion: None,
            message: None,
            blocked: false,
        };
        match action {
            PresetAction::Save | PresetAction::Rename(_) => {
                let name = match action {
                    PresetAction::Rename(id) => inputs.preset(id).map(|p| p.name.clone()),
                    _ => None,
                };
                let input = cx.new(|cx| {
                    let mut input = Input::new("Preset name", cx)
                        .placeholder("Preset name")
                        .max_length(MAX_PRESET_NAME);
                    input.set_description(
                        Some(format!("Up to {MAX_PRESET_NAME} characters").into()),
                        cx,
                    );
                    if let Some(name) = name {
                        input.set_text(name, cx);
                        input.select_all(cx);
                    }
                    input
                });
                prompt._watch = Some(cx.subscribe(&input, |this, _, event, cx| match event {
                    InputEvent::Submitted => this.confirm(cx),
                    InputEvent::Changed => cx.notify(),
                }));
                prompt.name = Some(input);
            }
            PresetAction::Delete(id) | PresetAction::Update(id) => {
                self.presets.prompt = Some(prompt);
                self.check_setups(id, false, cx);
                return;
            }
        }
        self.presets.prompt = Some(prompt);
        cx.notify();
    }

    fn check_setups(&mut self, id: Uuid, confirm_delete: bool, cx: &mut Context<Self>) {
        let Some(prompt) = self.presets.prompt.as_mut() else {
            return;
        };
        let Some(preset) = self
            .source
            .script()
            .and_then(|script| script_inputs::inputs(script, cx))
            .and_then(|inputs| inputs.preset(id))
        else {
            self.presets.prompt = None;
            cx.notify();
            return;
        };
        let name = preset.name.clone();
        let deleting = matches!(prompt.action, PresetAction::Delete(_));
        let library = AccountsStore::read(cx);
        if library.open_error().is_some() {
            prompt.blocked = true;
            prompt.message = Some("Mira couldn't check which setups use this preset.".into());
            cx.notify();
            return;
        }
        let names = library
            .setups()
            .iter()
            .filter(|s| s.uses(id))
            .map(|s| crate::windows::redacted::setup(s.id(), s.name.clone(), cx))
            .collect::<Vec<_>>()
            .join(", ");
        if confirm_delete && names.is_empty() {
            self.apply(cx);
            return;
        }
        prompt.blocked = deleting && !names.is_empty();
        prompt.message = Some(match (deleting, names.is_empty()) {
            (true, true) => "Your saved inputs stay the same.".to_owned(),
            (true, false) => {
                format!("Choose another preset in {names} before deleting {name}.")
            }
            (false, true) => "This replaces the preset with the saved inputs.".to_owned(),
            (false, false) => format!(
                "This replaces the preset with the saved inputs and changes future runs of {names}."
            ),
        });
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.valid_name(cx) {
            return;
        }
        let Some(prompt) = self.presets.prompt.as_mut().filter(|p| !p.blocked) else {
            return;
        };
        if let PresetAction::Delete(id) = prompt.action {
            prompt.blocked = true;
            prompt.deletion = Some(cx.spawn(async move |this, cx| {
                let saved = AccountsStore::sync(cx).await;
                let _ = this.update(cx, |form, cx| {
                    if saved.is_ok() {
                        form.check_setups(id, true, cx);
                    } else if let Some(prompt) = &mut form.presets.prompt {
                        prompt.message =
                            Some("Mira couldn't check which setups use this preset.".into());
                        cx.notify();
                    }
                });
            }));
            cx.notify();
        } else {
            self.apply(cx);
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let (Some(script), Some(prompt)) = (self.source.current_script(), &self.presets.prompt)
        else {
            return;
        };
        let action = prompt.action;
        let name = prompt
            .name
            .as_ref()
            .map(|input| input.read(cx).text().to_owned())
            .unwrap_or_default();
        let values = self.ready_values(cx);
        script_inputs::edit(script, cx, |inputs| match action {
            PresetAction::Save => {
                if let Some(values) = values {
                    inputs.create(&name, values)
                }
            }
            PresetAction::Rename(id) => inputs.rename(id, &name),
            PresetAction::Delete(id) => inputs.delete(id),
            PresetAction::Update(id) => {
                if let Some(values) = values
                    && let Some(p) = inputs.presets.iter_mut().find(|p| p.id == id)
                {
                    p.values = values
                }
            }
        });
        self.presets = State::default();
        cx.notify();
    }

    fn valid_name(&self, cx: &App) -> bool {
        let Some(prompt) = &self.presets.prompt else {
            return false;
        };
        let Some(name) = &prompt.name else {
            return true;
        };
        let except = if let PresetAction::Rename(id) = prompt.action {
            Some(id)
        } else {
            None
        };
        self.source
            .script()
            .and_then(|s| script_inputs::inputs(s, cx))
            .is_some_and(|i| i.name_available(name.read(cx).text(), except))
    }
}

fn dialog(form: &Entity<InputsForm>, cx: &App) -> Dialog {
    let inputs = form.read(cx);
    let prompt = inputs.presets.prompt.as_ref();
    let about = |verb: &str, id: Uuid| {
        let script = inputs.source.script();
        let saved = script.and_then(|script| script_inputs::inputs(script, cx));
        match saved.and_then(|saved| saved.preset(id)) {
            Some(preset) => format!("{verb} {}?", preset.name).into(),
            None => SharedString::from(format!("{verb} preset")),
        }
    };
    let (title, label, variant) = match prompt.map(|p| p.action) {
        Some(PresetAction::Delete(id)) => (about("Delete", id), "Delete preset", Variant::Danger),
        Some(PresetAction::Update(id)) => (about("Update", id), "Update preset", Variant::Primary),
        Some(PresetAction::Rename(_)) => ("Rename preset".into(), "Rename", Variant::Primary),
        _ => ("Save as preset".into(), "Save", Variant::Primary),
    };
    let valid = inputs.valid_name(cx);
    let this = form.downgrade();
    let close = move |_: &mut Window, cx: &mut App| {
        let _ = this.update(cx, |form, cx| {
            form.presets.prompt = None;
            cx.notify();
        });
    };
    let cancel = close.clone();
    let this = form.downgrade();
    Dialog::new("preset-dialog", prompt.is_some(), title)
        .width(px(340.0))
        .when(
            prompt.is_some_and(|p| p.action == PresetAction::Save),
            |d| {
                d.description(
                    "A preset keeps a copy of this script's saved inputs so you can use them again.",
                )
            },
        )
        .when_some(prompt.and_then(|p| p.message.clone()), Dialog::description)
        .when_some(prompt.and_then(|p| p.name.clone()), |d, name| {
            let text = name.read(cx).text();
            let duplicate = !valid && !text.trim().is_empty();
            let count = format!("{} / {MAX_PRESET_NAME}", text.chars().count());
            d.body(name)
                .footer_start_slot(
                    note(count, true, cx.theme()).font_features(mira_ui::theme::tabular()),
                )
                .when(duplicate, |d| d.body("That preset name is taken."))
        })
        .action(Button::new("cancel-preset", "Cancel").variant(Variant::Ghost).on_click(move |_, w, cx| cancel(w, cx)))
        .action(
            Button::new("confirm-preset", label)
                .variant(variant)
                .disabled(!valid || prompt.is_some_and(|p| p.blocked))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |form, cx| form.confirm(cx));
                }),
        )
        .on_close(close)
}

fn menu(form: &Entity<InputsForm>, manage: bool, cx: &App) -> Vec<MenuItem> {
    let inputs = form.read(cx);
    let Some(saved) = inputs
        .source
        .script()
        .and_then(|s| script_inputs::inputs(s, cx))
    else {
        return Vec::new();
    };
    let load = |label: SharedString, id| {
        let this = form.downgrade();
        MenuItem::action(label, move |_, cx| {
            let _ = this.update(cx, |f, cx| f.load_preset(id, cx));
        })
    };
    let mut items = saved
        .presets
        .iter()
        .map(|p| load(p.name.clone().into(), p.id).checked(saved.selected_preset_id == Some(p.id)))
        .collect::<Vec<_>>();
    if !manage {
        return items;
    }
    let action = |label, action| {
        let this = form.downgrade();
        MenuItem::action(label, move |_, cx| {
            let _ = this.update(cx, |f, cx| f.prompt(action, cx));
        })
    };
    let valid = inputs.ready_values(cx).is_some();
    items.push(MenuItem::separator());
    if let Some(p) = saved.selected()
        && edited(inputs, p, cx)
    {
        items.push(action("Update preset…", PresetAction::Update(p.id)).disabled(!valid));
    }
    items.push(action("Save as new…", PresetAction::Save).disabled(!valid));
    if let Some(p) = saved.selected() {
        items.push(MenuItem::separator());
        items.push(action("Rename…", PresetAction::Rename(p.id)));
        items.push(action("Delete…", PresetAction::Delete(p.id)).danger());
    }
    items
}

fn edited(inputs: &InputsForm, preset: &script_inputs::Preset, cx: &App) -> bool {
    let Some(definition) = inputs.definition() else {
        return false;
    };
    let Ok(values) = definition.resolve(&preset.values) else {
        return true;
    };
    inputs.ready_values(cx).as_ref() != Some(&values)
}

pub(in crate::windows) fn control(
    form: &Entity<InputsForm>,
    manage: bool,
    cx: &App,
) -> Option<AnyElement> {
    let inputs = form.read(cx);
    inputs.definition()?;
    let saved = script_inputs::inputs(inputs.source.script()?, cx)?;
    if !manage && saved.presets.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let label = saved.selected().map_or_else(
        || {
            if saved.presets.is_empty() {
                "Save as preset"
            } else {
                "Presets"
            }
        },
        |p| p.name.as_str(),
    );
    let trigger = Button::new("presets-trigger", label.to_owned())
        .min_w_0()
        .max_w_full()
        .size(Size::Small)
        .variant(Variant::Ghost)
        .when(!manage, |button| button.tooltip(label.to_owned()))
        .start_slot(icon(Icon::Bookmark, theme.tone(Tone::Accent).0));
    let this = form.downgrade();
    let button = if saved.presets.is_empty() {
        trigger
            .disabled(inputs.ready_values(cx).is_none())
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |f, cx| f.prompt(PresetAction::Save, cx));
            })
            .into_any_element()
    } else {
        DropdownMenu::new("script-presets")
            .width(px(256.0))
            .align(Align::End)
            .trigger(trigger.end_slot(small_icon(Icon::ChevronDown, theme.muted_foreground)))
            .items(move |_, cx| {
                this.upgrade()
                    .map_or_else(Vec::new, |form| menu(&form, manage, cx))
            })
            .into_any_element()
    };
    let this = form.downgrade();
    Some(
        h_flex()
            .min_w_0()
            .when(!manage, |row| row.justify_end())
            .gap(theme.space(1.0))
            .child(
                div()
                    .min_w_0()
                    .when(!manage, |d| d.max_w(px(184.0)))
                    .child(button),
            )
            .when(
                saved.selected().is_some_and(|p| edited(inputs, p, cx)),
                |row| row.child(note("Edited", true, theme).flex_none()),
            )
            .when(inputs.presets.undo.is_some(), |row| {
                row.child(
                    Button::new("undo-switch", "Undo")
                        .size(Size::Small)
                        .variant(Variant::Ghost)
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |f, cx| f.undo_switch(cx));
                        }),
                )
            })
            .when(manage, |row| row.child(dialog(form, cx)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{
        self,
        setups::{Setup, Step},
    };
    use std::fs;

    #[gpui::test]
    fn switching_and_undo_restore_the_selection_and_unfinished_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let path = folder.join("farm.ts");
        let (form, daily, stack) = cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            accounts::install_from(&folder, cx);
            script_inputs::init(folder.join("inputs"), cx);
            let read = Ok(script_inputs::extract(
                "farm.ts",
                &path,
                include_str!("../../../examples/farm.ts"),
            )
            .unwrap());
            let form = cx.new(|cx| InputsForm::saved(ScriptFile::new(&path, None), read, None, cx));
            let mut values = form.read(cx).edited().unwrap();
            script_inputs::edit(&path, cx, |i| {
                values.insert("quantity".into(), 500.into());
                i.create("Daily", values.clone());
                values.insert("quantity".into(), 1000.into());
                i.create("Full stack", values);
            });
            let presets = &script_inputs::inputs(&path, cx).unwrap().presets;
            (form, presets[0].id, presets[1].id)
        });
        cx.run_until_parked();
        form.update(cx, |form, cx| {
            script_inputs::edit(&path, cx, |i| i.selected_preset_id = None);
            form.load_preset(daily, cx);
            assert!(form.presets.undo.is_some());
            form.load_preset(daily, cx);
            assert!(form.presets.undo.is_some());
            form.undo_switch(cx);
            assert!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .selected()
                    .is_none()
            );
            assert!(form.presets.undo.is_none());
            form.load_preset(daily, cx);
            assert!(form.presets.undo.is_some());
        });
        cx.run_until_parked();
        let quantity = form.read_with(cx, |form, _| {
            let index = form
                .definition()
                .unwrap()
                .fields()
                .iter()
                .position(|f| f.key == "quantity")
                .unwrap();
            form.text(index).unwrap()
        });
        quantity.update(cx, |input, cx| input.set_text("600", cx));
        cx.run_until_parked();
        quantity.update(cx, |input, cx| input.set_text("500", cx));
        cx.run_until_parked();
        form.update(cx, |form, cx| {
            assert!(form.presets.undo.is_none());
            form.load_preset(stack, cx);
            assert!(form.presets.undo.is_none());
            form.load_preset(daily, cx);
            assert!(form.presets.undo.is_none());
        });
        cx.run_until_parked();
        quantity.update(cx, |input, cx| input.set_text("750", cx));
        cx.run_until_parked();
        quantity.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        form.update(cx, |form, cx| {
            assert!(form.ready_values(cx).is_none());
            form.load_preset(stack, cx);
            assert_eq!(form.ready_values(cx).unwrap()["quantity"], 1000);
            form.load_preset(daily, cx);
            assert_eq!(form.ready_values(cx).unwrap()["quantity"], 500);
            assert!(form.presets.undo.is_some());
        });
        cx.run_until_parked();
        form.update(cx, |form, cx| form.undo_switch(cx));
        cx.run_until_parked();
        form.update(cx, |form, cx| {
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(saved.current["quantity"], 750);
            assert_eq!(saved.selected().unwrap().id, daily);
            assert_eq!(saved.selected().unwrap().values["quantity"], 500);
            assert!(form.ready_values(cx).is_none());
            let mut outdated = saved.current.clone();
            outdated.insert("quantity".into(), 0.into());
            script_inputs::edit(&path, cx, |i| {
                let prev = i.current.clone();
                i.create("Outdated", outdated);
                i.current = prev;
                i.selected_preset_id = Some(daily);
            });
            let outdated = script_inputs::inputs(&path, cx)
                .unwrap()
                .presets
                .last()
                .unwrap()
                .id;
            form.load_preset(outdated, cx);
            form.load_preset(outdated, cx);
            form.load_preset(stack, cx);
            form.undo_switch(cx);
            let restored = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(restored.selected().unwrap().id, daily);
            assert_eq!(restored.current["quantity"], 750);
            assert!(form.ready_values(cx).is_none());
            form.load_preset(outdated, cx);
            form.load_preset(outdated, cx);
            form.undo_switch(cx);
            let restored = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(restored.selected().unwrap().id, daily);
            assert_eq!(restored.current["quantity"], 750);
            assert!(form.ready_values(cx).is_none());
            form.load_preset(daily, cx);
            assert_eq!(form.ready_values(cx).unwrap()["quantity"], 500);
            script_inputs::edit(&path, cx, |i| i.delete(outdated));
            form.prompt(PresetAction::Rename(daily), cx);
            let name = form.presets.prompt.as_ref().unwrap().name.clone().unwrap();
            name.update(cx, |input, cx| input.set_text("Restock", cx));
            form.confirm(cx);
            assert_eq!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .selected()
                    .unwrap()
                    .name,
                "Restock"
            );
        });
        cx.run_until_parked();
        form.update(cx, |form, cx| form.prompt(PresetAction::Delete(daily), cx));
        cx.run_until_parked();
        assert!(!form.read_with(cx, |form, _| form.presets.prompt.as_ref().unwrap().blocked));
        let morning = Step {
            script: path.clone(),
            preset: Some(daily),
        };
        let queue = vec![Step::of("boss.ts"), morning];
        let morning = Setup::new("Morning".into(), Vec::new(), queue);
        accounts::write_setups(&folder, vec![morning]);
        form.update(cx, |form, cx| form.confirm(cx));
        cx.run_until_parked();
        form.update(cx, |form, cx| {
            let prompt = form.presets.prompt.as_ref().unwrap();
            assert!(prompt.blocked);
            assert!(prompt.message.as_ref().unwrap().contains("Morning"));
            form.confirm(cx);
            assert!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .preset(daily)
                    .is_some()
            );
        });
        let blocked = crate::data_file::block_replacement(folder.join("accounts.json"));
        form.update(cx, |form, cx| {
            let setup = AccountsStore::read(cx).setups()[0].id();
            AccountsStore::edit_setup(setup, |setup| setup.queue[1].preset = None, cx).unwrap();
            form.prompt(PresetAction::Delete(daily), cx);
            form.confirm(cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(AccountsStore::read(cx).setups()[0].uses(daily));
            assert!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .preset(daily)
                    .is_some()
            );
        });
        drop(blocked);
        form.update(cx, |form, cx| form.prompt(PresetAction::Delete(stack), cx));
        cx.run_until_parked();
        form.update(cx, |form, cx| form.confirm(cx));
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .preset(stack)
                    .is_none()
            )
        });
        fs::remove_dir_all(folder).unwrap();
    }
}
