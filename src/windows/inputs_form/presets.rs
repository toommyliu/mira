use super::*;
use crate::{
    accounts::{AccountsStore, setups::SetupId},
    script_inputs::MAX_PRESET_NAME,
};
use mira_ui::{
    ActiveTheme as _,
    primitives::{Align, Dialog, DropdownMenu, MenuItem, icon, small_icon},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetAction {
    Save,
    Update(Uuid),
    Edit,
}

type SetupRef = (SetupId, String);

struct EditRow {
    id: Uuid,
    original: String,
    name: Entity<Input>,
    used_by: Vec<SetupRef>,
    deleted: bool,
    _watch: Subscription,
}

enum Prompt {
    Save {
        name: Entity<Input>,
        _watch: Subscription,
    },
    Update {
        id: Uuid,
        used_by: Vec<SetupRef>,
        blocked: bool,
    },
    Edit {
        rows: Vec<EditRow>,
        setup_error: Option<&'static str>,
        saving: Option<gpui::Task<()>>,
        save_focus: FocusHandle,
    },
}

const SETUP_CHECK_FAILED: &str = "Mira couldn't check which setups use this preset.";
const SETUPS_CHECK_FAILED: &str = "Mira couldn't check which setups use these presets.";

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
        match action {
            PresetAction::Save => {
                let input = preset_name_input("Preset name", None, false, cx);
                let watch = cx.subscribe(&input, |this, _, event, cx| match event {
                    InputEvent::Submitted => this.confirm(cx),
                    InputEvent::Changed => cx.notify(),
                });
                self.presets.prompt = Some(Prompt::Save {
                    name: input,
                    _watch: watch,
                });
                cx.notify();
            }
            PresetAction::Update(id) => {
                self.presets.prompt = Some(Prompt::Update {
                    id,
                    used_by: Vec::new(),
                    blocked: false,
                });
                self.check_update_setups(id, cx);
            }
            PresetAction::Edit => {
                let presets = inputs.presets.clone();
                if presets.is_empty() {
                    return;
                }
                let (setup_error, used) = {
                    let library = AccountsStore::read(cx);
                    let setup_error = library.open_error().map(|_| SETUPS_CHECK_FAILED);
                    let used: Vec<Vec<SetupRef>> = presets
                        .iter()
                        .map(|preset| {
                            if setup_error.is_some() {
                                Vec::new()
                            } else {
                                setup_refs(preset.id, library)
                            }
                        })
                        .collect();
                    (setup_error, used)
                };
                let rows = presets
                    .into_iter()
                    .zip(used)
                    .enumerate()
                    .map(|(index, (preset, used_by))| {
                        let label = format!("Preset name for {}", preset.name);
                        let name = preset_name_input(label, Some(&preset.name), index == 0, cx);
                        let watch = cx.subscribe(&name, |this, _, event, cx| match event {
                            InputEvent::Submitted => this.confirm(cx),
                            InputEvent::Changed => {
                                this.sync_edit_validity(cx);
                                cx.notify();
                            }
                        });
                        EditRow {
                            id: preset.id,
                            original: preset.name,
                            name,
                            used_by,
                            deleted: false,
                            _watch: watch,
                        }
                    })
                    .collect();
                self.presets.prompt = Some(Prompt::Edit {
                    rows,
                    setup_error,
                    saving: None,
                    save_focus: cx.focus_handle(),
                });
                cx.notify();
            }
        }
    }

    fn check_update_setups(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(Prompt::Update {
            used_by, blocked, ..
        }) = self.presets.prompt.as_mut()
        else {
            return;
        };
        let exists = self
            .source
            .script()
            .and_then(|script| script_inputs::inputs(script, cx))
            .is_some_and(|inputs| inputs.preset(id).is_some());
        if !exists {
            self.presets.prompt = None;
            cx.notify();
            return;
        }
        let library = AccountsStore::read(cx);
        if library.open_error().is_some() {
            *blocked = true;
            used_by.clear();
            cx.notify();
            return;
        }
        *blocked = false;
        *used_by = setup_refs(id, library);
        cx.notify();
    }

    fn delete_edit_row(&mut self, id: Uuid, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let Some(Prompt::Edit {
            rows,
            setup_error,
            saving,
            save_focus,
        }) = self.presets.prompt.as_mut()
        else {
            return None;
        };
        if saving.is_some() || setup_error.is_some() {
            return None;
        }
        let index = rows
            .iter()
            .position(|row| row.id == id && !row.deleted && row.used_by.is_empty())?;
        rows[index].deleted = true;
        let next = rows[index + 1..]
            .iter()
            .chain(rows[..index].iter().rev())
            .find(|row| !row.deleted)
            .map(|row| row.name.focus_handle(cx))
            .unwrap_or_else(|| save_focus.clone());
        self.sync_edit_validity(cx);
        cx.notify();
        Some(next)
    }

    fn sync_edit_validity(&mut self, cx: &mut Context<Self>) {
        let Some(Prompt::Edit { rows, .. }) = &self.presets.prompt else {
            return;
        };
        let errors = self.edit_row_errors(rows, cx);
        for (row, error) in rows.iter().zip(errors) {
            if !row.deleted {
                row.name
                    .update(cx, |input, cx| input.set_invalid(error.is_some(), cx));
            }
        }
    }

    fn set_edit_inputs_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        let Some(Prompt::Edit { rows, .. }) = &self.presets.prompt else {
            return;
        };
        for row in rows {
            if !row.deleted {
                row.name
                    .update(cx, |input, cx| input.set_disabled(disabled, cx));
            }
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.can_confirm(cx) {
            return;
        }
        if let Some(Prompt::Edit { rows, saving, .. }) = self.presets.prompt.as_mut() {
            let has_deletions = rows.iter().any(|row| row.deleted);
            if has_deletions {
                *saving = Some(cx.spawn(async move |this, cx| {
                    let saved = AccountsStore::sync(cx).await;
                    let _ = this.update(cx, |form, cx| form.finish_edit_sync(saved.is_ok(), cx));
                }));
                self.set_edit_inputs_disabled(true, cx);
                cx.notify();
                return;
            }
        }
        self.apply(cx);
    }

    fn finish_edit_sync(&mut self, synced: bool, cx: &mut Context<Self>) {
        let Some(Prompt::Edit { saving, .. }) = self.presets.prompt.as_mut() else {
            return;
        };
        *saving = None;
        self.set_edit_inputs_disabled(false, cx);
        let Some(Prompt::Edit {
            rows, setup_error, ..
        }) = self.presets.prompt.as_mut()
        else {
            return;
        };
        let library = AccountsStore::read(cx);
        if !synced || library.open_error().is_some() {
            *setup_error = Some(SETUPS_CHECK_FAILED);
            for row in rows.iter_mut() {
                row.deleted = false;
                row.used_by.clear();
            }
            self.sync_edit_validity(cx);
            cx.notify();
            return;
        }
        let mut blocked = false;
        for row in rows.iter_mut() {
            row.used_by = setup_refs(row.id, library);
            if row.deleted && !row.used_by.is_empty() {
                row.deleted = false;
                blocked = true;
            }
        }
        if blocked || !self.can_confirm(cx) {
            self.sync_edit_validity(cx);
            cx.notify();
            return;
        }
        self.apply(cx);
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let (Some(script), Some(prompt)) = (self.source.current_script(), &self.presets.prompt)
        else {
            return;
        };
        let values = self.ready_values(cx);
        let clear_undo = match prompt {
            Prompt::Save { name, .. } => {
                let name = name.read(cx).text().to_owned();
                script_inputs::edit(script, cx, |inputs| {
                    if let Some(values) = values {
                        inputs.create(&name, values);
                    }
                });
                true
            }
            Prompt::Update { id, .. } => {
                let id = *id;
                script_inputs::edit(script, cx, |inputs| {
                    if let Some(values) = values
                        && let Some(p) = inputs.presets.iter_mut().find(|p| p.id == id)
                    {
                        p.values = values;
                    }
                });
                true
            }
            Prompt::Edit { rows, .. } => {
                let deleted: Vec<Uuid> = rows
                    .iter()
                    .filter(|row| row.deleted)
                    .map(|row| row.id)
                    .collect();
                let renamed: Vec<(Uuid, String)> = rows
                    .iter()
                    .filter(|row| !row.deleted)
                    .filter_map(|row| {
                        let name = row.name.read(cx).text().trim();
                        (name != row.original).then(|| (row.id, name.to_owned()))
                    })
                    .collect();
                script_inputs::edit(script, cx, |inputs| {
                    for id in deleted {
                        inputs.delete(id);
                    }
                    for (id, name) in renamed {
                        inputs.rename(id, &name);
                    }
                });
                false
            }
        };
        if clear_undo {
            self.presets = State::default();
        } else {
            self.presets.prompt = None;
        }
        cx.notify();
    }

    fn can_confirm(&self, cx: &App) -> bool {
        let Some(prompt) = &self.presets.prompt else {
            return false;
        };
        match prompt {
            Prompt::Save { name, .. } => self
                .source
                .script()
                .and_then(|s| script_inputs::inputs(s, cx))
                .is_some_and(|i| i.name_available(name.read(cx).text(), None)),
            Prompt::Update { blocked, .. } => !blocked,
            Prompt::Edit { rows, saving, .. } => {
                saving.is_none()
                    && edit_dirty(rows, cx)
                    && self.edit_row_errors(rows, cx).iter().all(Option::is_none)
            }
        }
    }

    fn edit_row_errors(&self, rows: &[EditRow], cx: &App) -> Vec<Option<&'static str>> {
        let saved = self
            .source
            .script()
            .and_then(|s| script_inputs::inputs(s, cx));
        let external: Vec<&str> = saved
            .map(|inputs| {
                inputs
                    .presets
                    .iter()
                    .filter(|preset| !rows.iter().any(|row| row.id == preset.id))
                    .map(|preset| preset.name.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let edited: Vec<Option<&str>> = rows
            .iter()
            .map(|row| (!row.deleted).then(|| row.name.read(cx).text().trim()))
            .collect();
        let effective: Vec<Option<&str>> = rows
            .iter()
            .zip(&edited)
            .map(|(row, name)| {
                let name = (*name)?;
                if name != row.original {
                    Some(name)
                } else {
                    saved.and_then(|inputs| inputs.preset(row.id).map(|p| p.name.as_str()))
                }
            })
            .collect();
        edited
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let name = (*name)?;
                if name.is_empty() {
                    return Some("Enter a preset name.");
                }
                let target = effective[index]?;
                let changed = name != rows[index].original;
                let duplicate = effective.iter().enumerate().any(|(other, other_name)| {
                    other != index
                        && other_name.is_some_and(|other| other.eq_ignore_ascii_case(target))
                }) || (changed
                    && external
                        .iter()
                        .any(|other| other.eq_ignore_ascii_case(target)));
                duplicate.then_some("A preset with that name already exists.")
            })
            .collect()
    }
}

fn preset_name_input(
    label: impl Into<SharedString>,
    initial: Option<&str>,
    select: bool,
    cx: &mut App,
) -> Entity<Input> {
    cx.new(|cx| {
        let mut input = Input::new(label, cx)
            .placeholder("Preset name")
            .max_length(MAX_PRESET_NAME);
        input.set_description(
            Some(format!("Up to {MAX_PRESET_NAME} characters").into()),
            cx,
        );
        if let Some(name) = initial {
            input.set_text(name.to_owned(), cx);
            if select {
                input.select_all(cx);
            }
        }
        input
    })
}

fn setup_refs(id: Uuid, library: &AccountsStore) -> Vec<SetupRef> {
    library
        .setups()
        .iter()
        .filter(|s| s.uses(id))
        .map(|s| (s.id(), s.name.clone()))
        .collect()
}

fn format_setups(setups: &[SetupRef], cx: &App) -> Option<String> {
    let names: Vec<SharedString> = setups
        .iter()
        .map(|(id, name)| crate::windows::redacted::setup(*id, name.clone(), cx))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

fn edit_dirty(rows: &[EditRow], cx: &App) -> bool {
    rows.iter()
        .any(|row| row.deleted || row.name.read(cx).text().trim() != row.original)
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
    let (title, label, width) = match prompt {
        Some(Prompt::Update { id, .. }) => (about("Update", *id), "Update preset", px(340.0)),
        Some(Prompt::Edit { .. }) => ("Edit presets".into(), "Save", px(380.0)),
        _ => ("Save preset".into(), "Save", px(340.0)),
    };
    let can_confirm = inputs.can_confirm(cx);
    let busy = matches!(
        prompt,
        Some(Prompt::Edit {
            saving: Some(_),
            ..
        })
    );
    let this = form.downgrade();
    let close = move |_: &mut Window, cx: &mut App| {
        let _ = this.update(cx, |form, cx| {
            form.presets.prompt = None;
            cx.notify();
        });
    };
    let cancel = close.clone();
    let confirm_form = form.downgrade();
    let mut dialog = Dialog::new("preset-dialog", prompt.is_some(), title).width(width);
    match prompt {
        Some(Prompt::Save { name, .. }) => {
            let text = name.read(cx).text();
            let duplicate = !can_confirm && !text.trim().is_empty();
            let count = format!("{} / {MAX_PRESET_NAME}", text.chars().count());
            dialog = dialog
                .description("Save a copy of these inputs to reuse later.")
                .body(name.clone())
                .footer_start_slot(
                    note(count, true, cx.theme()).font_features(mira_ui::theme::tabular()),
                )
                .when(duplicate, |d| {
                    d.body("A preset with that name already exists.")
                });
        }
        Some(Prompt::Update {
            used_by, blocked, ..
        }) => {
            let message = if *blocked {
                SETUP_CHECK_FAILED.to_owned()
            } else {
                match format_setups(used_by, cx) {
                    None => "This updates the preset with your current saved inputs.".to_owned(),
                    Some(names) => format!(
                        "This updates the preset with your current saved inputs and affects future runs of {names}."
                    ),
                }
            };
            dialog = dialog.description(message);
        }
        Some(Prompt::Edit {
            rows,
            setup_error,
            saving,
            ..
        }) => {
            let theme = cx.theme();
            let errors = inputs.edit_row_errors(rows, cx);
            let remaining = rows.iter().any(|row| !row.deleted);
            dialog = dialog
                .max_height(px(420.0))
                .when_some(*setup_error, Dialog::description);
            if remaining {
                for (index, (row, error)) in rows.iter().zip(errors).enumerate() {
                    if row.deleted {
                        continue;
                    }
                    let id = row.id;
                    let used_by = format_setups(&row.used_by, cx);
                    let blocked =
                        saving.is_some() || setup_error.is_some() || !row.used_by.is_empty();
                    let delete_form = form.downgrade();
                    dialog = dialog.body(
                        v_flex()
                            .gap(theme.space(1.0))
                            .child(
                                h_flex()
                                    .gap(theme.space(1.5))
                                    .items_center()
                                    .child(div().flex_1().min_w_0().child(row.name.clone()))
                                    .child(
                                        Button::icon(
                                            ("delete-preset", index),
                                            Icon::Trash,
                                            format!("Delete {}", row.original),
                                        )
                                        .variant(Variant::Ghost)
                                        .size(Size::Small)
                                        .disabled(blocked)
                                        .on_click(
                                            move |_, window, cx| {
                                                if let Ok(Some(focus)) = delete_form
                                                    .update(cx, |form, cx| {
                                                        form.delete_edit_row(id, cx)
                                                    })
                                                {
                                                    window.focus(&focus, cx);
                                                }
                                            },
                                        ),
                                    ),
                            )
                            .when_some(error, |column, message| {
                                column
                                    .child(note(message, true, theme).text_color(theme.destructive))
                            })
                            .when_some(used_by, |column, setups| {
                                column.child(note(format!("Used by {setups}"), true, theme))
                            }),
                    );
                }
            } else {
                dialog = dialog.body(note("All presets will be removed.", true, theme));
            }
        }
        None => {}
    }
    dialog
        .action(
            Button::new("cancel-preset", "Cancel")
                .variant(Variant::Ghost)
                .on_click(move |_, w, cx| cancel(w, cx)),
        )
        .action(
            Button::new("confirm-preset", label)
                .variant(Variant::Primary)
                .when_some(
                    match prompt {
                        Some(Prompt::Edit { save_focus, .. }) => Some(save_focus.clone()),
                        _ => None,
                    },
                    Button::focus,
                )
                .busy(busy)
                .disabled(!can_confirm)
                .on_click(move |_, _, cx| {
                    let _ = confirm_form.update(cx, |form, cx| form.confirm(cx));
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
    items.push(action("Edit presets…", PresetAction::Edit));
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
                "Save preset…"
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
            form.prompt(PresetAction::Edit, cx);
            let daily_name = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => {
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            daily_name.update(cx, |input, cx| input.set_text("Restock", cx));
            assert!(form.can_confirm(cx));
            form.confirm(cx);
            assert_eq!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .selected()
                    .unwrap()
                    .name,
                "Restock"
            );
            form.prompt(PresetAction::Edit, cx);
            let stack_name = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => {
                    rows.iter().find(|r| r.id == stack).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            stack_name.update(cx, |input, cx| input.set_text("restock", cx));
            assert!(!form.can_confirm(cx));
            form.delete_edit_row(daily, cx);
            assert!(form.can_confirm(cx));
        });
        cx.run_until_parked();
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
            let Some(Prompt::Edit { rows, .. }) = form.presets.prompt.as_ref() else {
                panic!("expected edit prompt to stay open when setup uses deleted preset");
            };
            let daily_row = rows.iter().find(|r| r.id == daily).unwrap();
            assert!(!daily_row.deleted);
            assert!(daily_row.used_by.iter().any(|(_, name)| name == "Morning"));
            assert!(!form.can_confirm(cx));
            form.delete_edit_row(daily, cx);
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
            form.prompt(PresetAction::Edit, cx);
            form.delete_edit_row(daily, cx);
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
        form.read_with(cx, |form, _| {
            let Some(Prompt::Edit {
                rows, setup_error, ..
            }) = form.presets.prompt.as_ref()
            else {
                panic!("expected edit prompt after failed sync");
            };
            assert!(setup_error.is_some());
            assert!(rows.iter().all(|row| !row.deleted));
        });
        drop(blocked);
        form.update(cx, |form, cx| {
            form.prompt(PresetAction::Edit, cx);
            form.delete_edit_row(stack, cx);
            form.confirm(cx);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let inputs = script_inputs::inputs(&path, cx).unwrap();
            assert!(inputs.preset(stack).is_none());
            assert_eq!(inputs.selected().unwrap().id, daily);
            assert_eq!(inputs.current["quantity"], 500);
        });
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn edit_presets_validates_sync_rechecks_swaps_and_preserves_undo(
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
                i.selected_preset_id = None;
            });
            let presets = &script_inputs::inputs(&path, cx).unwrap().presets;
            (form, presets[0].id, presets[1].id)
        });
        cx.run_until_parked();

        form.update(cx, |form, cx| {
            form.load_preset(daily, cx);
            assert!(form.presets.undo.is_some());
            form.prompt(PresetAction::Edit, cx);
            assert!(!form.can_confirm(cx));
            let daily_input = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => {
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            daily_input.update(cx, |input, cx| input.set_text("   ", cx));
            assert!(!form.can_confirm(cx));
            form.delete_edit_row(stack, cx);
            form.presets.prompt = None;
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(saved.preset(daily).unwrap().name, "Daily");
            assert_eq!(saved.preset(stack).unwrap().name, "Full stack");

            form.prompt(PresetAction::Edit, cx);
            let (daily_input, stack_input) = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => (
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone(),
                    rows.iter().find(|r| r.id == stack).unwrap().name.clone(),
                ),
                _ => panic!("expected edit prompt"),
            };
            daily_input.update(cx, |input, cx| input.set_text("Full stack", cx));
            assert!(!form.can_confirm(cx));
            stack_input.update(cx, |input, cx| input.set_text("Daily", cx));
            assert!(form.can_confirm(cx));
            form.confirm(cx);
            assert!(form.presets.undo.is_some());
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(saved.preset(daily).unwrap().name, "Full stack");
            assert_eq!(saved.preset(stack).unwrap().name, "Daily");
        });
        cx.run_until_parked();

        form.update(cx, |form, cx| {
            form.prompt(PresetAction::Edit, cx);
            let daily_input = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => {
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            let mut extra = script_inputs::inputs(&path, cx).unwrap().current.clone();
            extra.insert("quantity".into(), 250.into());
            script_inputs::edit(&path, cx, |i| {
                i.rename(stack, "Externally renamed");
                let current = i.current.clone();
                let selected = i.selected_preset_id;
                i.create("Added elsewhere", extra);
                i.current = current;
                i.selected_preset_id = selected;
            });
            daily_input.update(cx, |input, cx| input.set_text("added elsewhere", cx));
            assert!(!form.can_confirm(cx));
            daily_input.update(cx, |input, cx| input.set_text("externally renamed", cx));
            assert!(!form.can_confirm(cx));
            daily_input.update(cx, |input, cx| input.set_text("Daily", cx));
            assert!(form.can_confirm(cx));
            daily_input.update(cx, |input, cx| input.set_text("Morning", cx));
            assert!(form.can_confirm(cx));
            form.confirm(cx);
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(saved.preset(daily).unwrap().name, "Morning");
            assert_eq!(saved.preset(stack).unwrap().name, "Externally renamed");
        });
        cx.run_until_parked();

        form.update(cx, |form, cx| {
            form.prompt(PresetAction::Edit, cx);
            let daily_input = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit { rows, .. } => {
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            form.delete_edit_row(stack, cx);
            form.confirm(cx);
            daily_input.update(cx, |input, cx| input.set_text("", cx));
        });
        cx.run_until_parked();
        form.read_with(cx, |form, cx| {
            assert!(matches!(form.presets.prompt, Some(Prompt::Edit { .. })));
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(saved.preset(daily).unwrap().name, "Morning");
            assert!(saved.preset(stack).is_some());
        });

        fs::write(folder.join("accounts.json"), "{").unwrap();
        cx.update(AccountsStore::reload);
        form.update(cx, |form, cx| {
            form.prompt(PresetAction::Edit, cx);
            let daily_input = match form.presets.prompt.as_ref().unwrap() {
                Prompt::Edit {
                    rows, setup_error, ..
                } => {
                    assert!(setup_error.is_some());
                    rows.iter().find(|r| r.id == daily).unwrap().name.clone()
                }
                _ => panic!("expected edit prompt"),
            };
            form.delete_edit_row(stack, cx);
            assert!(!form.can_confirm(cx));
            daily_input.update(cx, |input, cx| input.set_text("Renamed offline", cx));
            assert!(form.can_confirm(cx));
            form.confirm(cx);
            assert_eq!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .preset(daily)
                    .unwrap()
                    .name,
                "Renamed offline"
            );
            assert!(
                script_inputs::inputs(&path, cx)
                    .unwrap()
                    .preset(stack)
                    .is_some()
            );
        });
        cx.run_until_parked();

        fs::remove_file(folder.join("accounts.json")).unwrap();
        cx.update(AccountsStore::reload);
        form.update(cx, |form, cx| {
            form.prompt(PresetAction::Edit, cx);
            let ids: Vec<Uuid> = script_inputs::inputs(&path, cx)
                .unwrap()
                .presets
                .iter()
                .map(|p| p.id)
                .collect();
            for id in ids {
                form.delete_edit_row(id, cx);
            }
            assert!(form.can_confirm(cx));
            form.confirm(cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let saved = script_inputs::inputs(&path, cx).unwrap();
            assert!(saved.presets.is_empty());
            assert!(saved.selected().is_none());
            assert_eq!(saved.current["quantity"], 500);
        });
        fs::remove_dir_all(folder).unwrap();
    }
}
