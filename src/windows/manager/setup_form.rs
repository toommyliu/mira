use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use gpui::{
    AnyElement, App, AppContext as _, AsyncApp, Context, CursorStyle, Div, Entity, FocusHandle,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Pixels, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Toggled, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex, nav,
    primitives::{
        Button, Checkbox, CheckedState, Dialog, Flow, Icon, Input, InputEvent, Pose, Scrollbar,
        Sortable,
        button::{Size, Variant},
        icon, small_icon,
    },
    theme::tabular,
    v_flex,
};
use uuid::Uuid;

use super::{
    Manager, Page, Scope, Topic,
    commands::{self, ScriptRef, SetupDraft, SetupUpdateError},
    input,
    overview::small,
    picker::ROW,
    presets::{self, PresetMenu},
    run::{ACCOUNTS, footer_note},
    schedule::{field_label, loading},
    script_menu::{ScriptMenu, Slot},
    targets::{Picks, Roster, column_head},
    view::{Fade, list_fade},
    with,
};
use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{Launch, SetupId, Step},
    },
    script_inputs::{self, Preset},
    tabs::script_catalog::{self, ScriptCatalog},
    windows::redacted,
};

const WIDTH: Pixels = px(720.0);
const HEIGHT: Pixels = px(560.0);
const PRESETS_MIN: Pixels = px(96.0);

pub(super) struct StepDraft {
    key: usize,
    pub(super) pick: Step,
    grip: FocusHandle,
    script: FocusHandle,
    preset: FocusHandle,
    remove: FocusHandle,
}

impl StepDraft {
    fn new(key: usize, pick: Step, cx: &App) -> Self {
        Self {
            key,
            pick,
            grip: cx.focus_handle(),
            script: cx.focus_handle(),
            preset: cx.focus_handle(),
            remove: cx.focus_handle(),
        }
    }

    fn controls(&self) -> [&FocusHandle; 4] {
        [&self.grip, &self.script, &self.preset, &self.remove]
    }
}

struct Carry {
    key: usize,
    before: Vec<usize>,
    _left: Subscription,
}

enum Stage {
    Editing,
    AskingDelete,
    Saving { sent: SetupDraft, _save: Task<()> },
}

pub(super) struct SetupForm {
    pub(super) open: bool,
    fade: Fade,
    editing: Option<SetupId>,
    revision: u64,
    pub(super) name: Entity<Input>,
    pub(super) steps: Vec<StepDraft>,
    next_key: usize,
    gone: HashSet<PathBuf>,
    pub(super) members: Picks,
    pub(super) menu: Option<ScriptMenu>,
    carry: Option<Carry>,
    pub(super) launch: Launch,
    stage: Stage,
    pub(super) error: Option<SharedString>,
    scroll: ScrollHandle,
    add: FocusHandle,
    delete: FocusHandle,
    keep: FocusHandle,
    _scan: Task<()>,
    _name: Subscription,
}

impl SetupForm {
    pub(super) fn reason(&self, cx: &App) -> Option<&'static str> {
        if self.name.read(cx).text().trim().is_empty() {
            Some(if self.hides_name(cx) {
                "Turn off Redact to name the setup"
            } else {
                "Name the setup"
            })
        } else if self.steps.iter().any(|step| self.missing(step)) {
            Some("Replace missing scripts before saving")
        } else {
            None
        }
    }

    fn hides_name(&self, cx: &App) -> bool {
        self.editing.is_some() && redacted::on(cx)
    }

    fn missing(&self, step: &StepDraft) -> bool {
        self.gone.contains(&step.pick.script)
    }

    fn presets<'a>(&self, step: &StepDraft, cx: &'a App) -> Option<&'a [Preset]> {
        if self.missing(step) {
            return None;
        }
        let inputs = script_inputs::inputs(&step.pick.script, cx);
        Some(inputs.map_or(&[], |inputs| &inputs.presets))
    }

    fn asking(&self, cx: &App) -> bool {
        matches!(self.stage, Stage::AskingDelete) && self.saved_name(cx).is_some()
    }

    fn saved_name(&self, cx: &App) -> Option<SharedString> {
        let setup = AccountsStore::read(cx).setup(self.editing?)?;
        Some(redacted::setup(setup.id(), setup.name.clone(), cx))
    }

    pub(super) fn script_in(&self, slot: Slot) -> Option<&Path> {
        match slot {
            Slot::New => None,
            Slot::Step(key) => Some(&self.step(key)?.pick.script),
        }
    }

    fn scripts(&self) -> impl Iterator<Item = PathBuf> {
        self.steps.iter().map(|step| step.pick.script.clone())
    }

    fn step(&self, key: usize) -> Option<&StepDraft> {
        self.steps.iter().find(|step| step.key == key)
    }

    fn position(&self, key: usize) -> Option<usize> {
        self.steps.iter().position(|step| step.key == key)
    }

    fn draft(&self, cx: &App) -> SetupDraft {
        let accounts = AccountsStore::read(cx).accounts().iter();
        SetupDraft {
            name: self.name.read(cx).text().trim().to_owned(),
            members: accounts
                .map(Account::id)
                .filter(|id| self.members.picked().contains(id))
                .collect(),
            queue: self
                .steps
                .iter()
                .map(|StepDraft { pick, .. }| (ScriptRef::Path(pick.script.clone()), pick.preset))
                .collect(),
            launch: self.launch,
        }
    }
}

async fn gone(scripts: Vec<PathBuf>, cx: &AsyncApp) -> HashSet<PathBuf> {
    cx.background_spawn(async move {
        scripts
            .into_iter()
            .filter(|script| !script.try_exists().unwrap_or(true))
            .collect()
    })
    .await
}

fn listed(script: &Path, cx: &App) -> bool {
    ScriptCatalog::latest(cx)
        .is_some_and(|library| library.entries.iter().any(|entry| entry.path == script))
}

impl Manager {
    pub(super) fn new_setup(
        &mut self,
        members: Vec<AccountId>,
        queue: Vec<Step>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_setup_form(None, String::new(), members, queue, Launch::default(), cx);
    }

    pub(super) fn edit_setup(&mut self, id: SetupId, _: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = AccountsStore::read(cx).setup(id).cloned() else {
            return;
        };
        let (name, members, queue) = (setup.name, setup.members, setup.queue);
        self.open_setup_form(Some(id), name, members, queue, setup.launch, cx);
    }

    fn open_setup_form(
        &mut self,
        editing: Option<SetupId>,
        name: String,
        mut members: Vec<AccountId>,
        queue: Vec<Step>,
        launch: Launch,
        cx: &mut Context<Self>,
    ) {
        let store = AccountsStore::read(cx);
        if store.open_error().is_some() {
            return;
        }
        members.retain(|id| store.account(id).is_some());
        let revision = store.generation();
        let name = input(
            name,
            |cx| {
                Input::new("Setup name", cx)
                    .placeholder("Setup name")
                    .title()
            },
            cx,
        );
        let named = cx.subscribe(&name, |this, _, event, cx| match event {
            InputEvent::Submitted => this.save_setup_form(cx),
            InputEvent::Changed => this.change_setup_form(cx, |_, _| {}),
        });
        let steps: Vec<StepDraft> = queue
            .into_iter()
            .enumerate()
            .map(|(key, step)| StepDraft::new(key, step, cx))
            .collect();
        self.setup_form = Some(SetupForm {
            open: true,
            fade: Fade::default(),
            editing,
            revision,
            name,
            next_key: steps.len(),
            steps,
            gone: HashSet::new(),
            members: Picks::new(Scope::All, members, cx),
            menu: None,
            carry: None,
            launch,
            stage: Stage::Editing,
            error: None,
            scroll: ScrollHandle::new(),
            add: cx.focus_handle(),
            delete: cx.focus_handle(),
            keep: cx.focus_handle(),
            _scan: Self::find_gone_scripts(cx),
            _name: named,
        });
        cx.notify();
    }

    pub(super) fn refresh_setup_scripts(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.setup_form.as_mut().filter(|form| form.open) {
            drop(ScriptCatalog::refresh(cx));
            form._scan = Self::find_gone_scripts(cx);
        }
    }

    fn find_gone_scripts(cx: &mut Context<Self>) -> Task<()> {
        let scan = ScriptCatalog::ensure_fresh(cx);
        cx.spawn(async move |this, cx| {
            scan.await;
            let unlisted = this.read_with(cx, |this, cx| {
                this.setup_form
                    .iter()
                    .flat_map(SetupForm::scripts)
                    .filter(|script| !listed(script, cx))
                    .collect()
            });
            let Ok(unlisted) = unlisted else {
                return;
            };
            let gone = gone(unlisted, cx).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.setup_form {
                    form.gone = gone;
                    cx.notify();
                }
            });
        })
    }

    fn close_setup_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.setup_form {
            form.open = false;
            form.stage = Stage::Editing;
            form.menu = None;
            self.drag = None;
            cx.notify();
        }
    }

    fn change_setup_form(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut SetupForm, &mut Context<Self>),
    ) {
        if let Some(form) = self.setup_form.as_mut().filter(|form| form.open) {
            form.error = None;
            change(form, cx);
            cx.notify();
        }
    }

    pub(super) fn place_script(&mut self, slot: Slot, script: PathBuf, cx: &mut Context<Self>) {
        self.change_setup_form(cx, |form, cx| {
            form.gone.remove(&script);
            match slot {
                Slot::New => {
                    let step = StepDraft::new(form.next_key, Step::of(script), cx);
                    form.next_key += 1;
                    form.steps.push(step);
                    form.scroll.scroll_to_bottom();
                }
                Slot::Step(key) => {
                    let step = form.steps.iter_mut().find(|step| step.key == key);
                    if let Some(step) = step.filter(|step| step.pick.script != script) {
                        step.pick = Step::of(script);
                    }
                }
            }
        });
    }

    fn remove_step(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.change_setup_form(cx, |form, cx| {
            let Some(at) = form.position(key) else {
                return;
            };
            form.steps.remove(at);
            let next = form.steps.get(at).or(form.steps.last());
            window.focus(next.map_or(&form.add, |step| &step.remove), cx);
            nav::request_reveal(cx);
        });
    }

    fn move_step(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.change_setup_form(cx, |form, cx| {
            if from.max(to) < form.steps.len() {
                let step = form.steps.remove(from);
                form.steps.insert(to, step);
                nav::request_reveal(cx);
            }
        });
    }

    fn nudge_step(&mut self, key: usize, by: isize, cx: &mut Context<Self>) {
        let from = self.setup_form.as_ref().and_then(|form| form.position(key));
        if let Some(from) = from
            && let Some(to) = from.checked_add_signed(by)
        {
            self.move_step(from, to, cx);
        }
    }

    fn step_key(
        &mut self,
        key: usize,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        let step = self.setup_form.as_ref().and_then(|form| form.step(key));
        let on_a_control = step.is_some_and(|step| {
            let controls = step.controls();
            controls.iter().any(|control| control.is_focused(window))
        });
        if modifiers.alt
            && modifiers.number_of_modifiers() == 1
            && on_a_control
            && let Some(by) = way(event)
        {
            self.nudge_step(key, by, cx);
            cx.stop_propagation();
        }
    }

    fn grip_key(
        &mut self,
        key: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.setup_form else {
            return;
        };
        let carrying = form.carry.is_some();
        match (event.keystroke.key.as_str(), way(event)) {
            _ if event.keystroke.modifiers.modified() => return,
            ("space" | "enter", _) if carrying => form.carry = None,
            ("space" | "enter", _) => {
                let Some(step) = form.step(key) else {
                    return;
                };
                form.carry = Some(Carry {
                    key,
                    before: form.steps.iter().map(|step| step.key).collect(),
                    _left: cx.on_blur(&step.grip, window, |this, _, _| {
                        if let Some(form) = &mut this.setup_form {
                            form.carry = None;
                        }
                    }),
                });
            }
            ("escape", _) => {
                let Some(carry) = form.carry.take() else {
                    return;
                };
                let place = |key| carry.before.iter().position(|before| *before == key);
                form.steps.sort_by_key(|step| place(step.key));
            }
            (_, Some(by)) if carrying => self.nudge_step(key, by, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn pick_preset(
        &mut self,
        key: usize,
        preset: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_setup_form(cx, |form, cx| {
            let Some(at) = form.position(key) else {
                return;
            };
            form.steps[at].pick.preset = preset;
            let step = &form.steps[at];
            if preset.is_none() && form.presets(step, cx).is_none_or(<[_]>::is_empty) {
                window.focus(&step.script, cx);
            }
        });
    }

    pub(super) fn save_setup_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.setup_form.as_ref().filter(|form| {
            let busy = form.asking(cx) || matches!(form.stage, Stage::Saving { .. });
            form.open && !busy && form.reason(cx).is_none()
        }) else {
            return;
        };
        let (editing, revision) = (form.editing, Some(form.revision));
        let scripts = form.scripts().collect();
        let draft = form.draft(cx);
        let sent = draft.clone();
        let save = cx.spawn(async move |this, cx| {
            let gone = gone(scripts, cx).await;
            if !gone.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.change_setup_form(cx, |form, _| {
                        form.gone = gone;
                        form.stage = Stage::Editing;
                    })
                });
                return;
            }
            let saved = match editing {
                Some(id) => commands::update_setup(id, draft, revision, cx)
                    .await
                    .map(|()| id),
                None => commands::create_setup(draft, revision, cx).await,
            };
            let _ = this.update(cx, |this, cx| this.finish_setup_form(saved, cx));
        });
        self.change_setup_form(cx, |form, _| {
            form.stage = Stage::Saving { sent, _save: save }
        });
    }

    pub(super) fn finish_setup_form(
        &mut self,
        saved: Result<SetupId, SetupUpdateError>,
        cx: &mut Context<Self>,
    ) {
        match saved {
            Ok(id) => {
                self.settle(Topic::Edits);
                if let Some(form) = self.setup_form.as_mut().filter(|form| form.open)
                    && let Stage::Saving { sent, .. } = &form.stage
                    && form.draft(cx) != *sent
                {
                    form.editing = Some(id);
                    form.revision += 1;
                    form.stage = Stage::Editing;
                    return cx.notify();
                }
                self.close_setup_form(cx);
                self.set_page(Page::Overview(Scope::Setup(id)), cx);
            }
            Err(error) => self.change_setup_form(cx, |form, cx| {
                form.stage = Stage::Editing;
                if matches!(error, SetupUpdateError::Save(_)) {
                    form.revision = AccountsStore::read(cx).generation();
                }
                form.error = Some(error.to_string().into());
            }),
        }
    }

    pub(super) fn ask_delete_setup(
        &mut self,
        asking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_setup_form(cx, |form, cx| {
            let (stage, focus) = if asking {
                (Stage::AskingDelete, &form.keep)
            } else {
                (Stage::Editing, &form.delete)
            };
            window.focus(focus, cx);
            form.stage = stage;
        });
    }

    fn delete_edited_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.setup_form else {
            return;
        };
        let (Some(id), Stage::AskingDelete) = (form.editing, &form.stage) else {
            return;
        };
        let (revision, name, page) = (form.revision, form.name.entity_id(), self.page.clone());
        self.ask_delete_setup(false, window, cx);
        if let Err(error) = self.delete_setup(id, revision, cx) {
            self.finish_setup_form(Err(error), cx);
            return;
        }
        let manager = cx.weak_entity();
        AccountsStore::on_failure(cx, move |error, cx| {
            let _ = manager.update(cx, |manager, cx| {
                if let Some(form) = &mut manager.setup_form
                    && form.name.entity_id() == name
                {
                    form.open = true;
                    form.error = Some(error);
                    form.revision = AccountsStore::read(cx).generation();
                    manager.set_page(page, cx);
                }
            });
        });
        self.close_setup_form(cx);
    }

    pub(super) fn setup_dialog(
        &self,
        theme: &Theme,
        form: &SetupForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (title, save) = match form.editing {
            Some(_) => ("Edit setup", "Save"),
            None => ("New setup", "Create setup"),
        };
        let dialog = Dialog::new("setup-form", form.open, title);
        if form.fade.over(form.open, window, cx) {
            return dialog;
        }
        let roster = Roster::of_setup(&form.members, cx);
        let accounts = self.account_list(theme, &form.members, roster, window, cx);
        let columns = h_flex()
            .items_stretch()
            .size_full()
            .min_h_0()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.steps_section(theme, form, cx))
                    .child(launch_section(theme, form.launch, cx)),
            )
            .child(
                accounts
                    .flex_none()
                    .w(ACCOUNTS)
                    .border_l_1()
                    .border_color(theme.border),
            );
        let close = with(cx, |this, (), cx| this.close_setup_form(cx));
        let dialog = dialog
            .width(WIDTH)
            .panes(HEIGHT, columns)
            .title_slot(setup_title(theme, form, window, cx))
            .when(form.editing.is_some(), Dialog::opens_on_panel)
            .on_close(move |window, cx| close((), window, cx));
        let start = h_flex().flex_1().min_w_0().gap(theme.space(1.5));
        let name = form.saved_name(cx);
        if let Some(name) = name.clone().filter(|_| form.asking(cx)) {
            let question = SharedString::from(format!("Delete {name}? Its accounts stay in Mira."));
            let keep =
                cx.listener(|this, _: &(), window, cx| this.ask_delete_setup(false, window, cx));
            return dialog
                .on_escape(move |window, cx| keep(&(), window, cx))
                .footer_start_slot(
                    start.child(
                        footer_note(theme, None, question.clone())
                            .text_size(small(theme))
                            .text_color(theme.popover_foreground),
                    ),
                )
                .action(
                    Button::new("setup-keep", "Keep setup")
                        .description(question.clone())
                        .variant(Variant::Ghost)
                        .focus(form.keep.clone())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_delete_setup(false, window, cx)
                        })),
                )
                .action(
                    Button::new("setup-delete-now", "Delete setup")
                        .description(question)
                        .variant(Variant::Danger)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.delete_edited_setup(window, cx)),
                        ),
                );
        }
        let saving = matches!(form.stage, Stage::Saving { .. });
        let delete = name.map(|_| {
            Button::new("setup-delete", "Delete")
                .variant(Variant::Ghost)
                .text_color(theme.destructive)
                .disabled(saving)
                .focus(form.delete.clone())
                .on_click(
                    cx.listener(|this, _, window, cx| this.ask_delete_setup(true, window, cx)),
                )
        });
        let reason = form.reason(cx);
        let note = footer_note(theme, form.error.clone(), reason.unwrap_or_default().into());
        dialog
            .footer_start_slot(start.children(delete).child(note))
            .action(
                Button::new("setup-save", save)
                    .variant(Variant::Primary)
                    .disabled(reason.is_some())
                    .busy(saving)
                    .when_some(reason, Button::description)
                    .on_click(cx.listener(|this, _, _, cx| this.save_setup_form(cx))),
            )
    }

    fn steps_section(&self, theme: &Theme, form: &SetupForm, cx: &mut Context<Self>) -> Div {
        let adding = form
            .menu
            .as_ref()
            .is_some_and(|menu| menu.slot == Slot::New);
        let add = h_flex().group(ADD).flex_none().child(
            self.script_popover(
                Slot::New,
                Button::new("setup-add-script", "Add script")
                    .variant(Variant::Ghost)
                    .focus(form.add.clone())
                    .flex_1()
                    .h(ROW)
                    .p_0()
                    .rounded(theme.radius.small)
                    .child(
                        h_flex()
                            .flex_1()
                            .text_color(if adding {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .group_hover(ADD, |label| label.text_color(theme.foreground))
                            .child(place(theme).child(icon(Icon::Plus, theme.muted_foreground)))
                            .child("Add script"),
                    ),
                cx,
            ),
        );
        let (rows, moved) = (cx.weak_entity(), cx.weak_entity());
        let steps = Sortable::new(
            v_flex()
                .id("setup-steps")
                .role(Role::List)
                .aria_label("Scripts")
                .flex_initial()
                .min_h_0()
                .pt(theme.space(1.0))
                .px(theme.space(2.0))
                .pb(theme.space(3.0)),
            Flow::Column,
            form.steps.iter().map(|step| step.key),
            move |(index, pose), window, cx| {
                rows.update(cx, |this, cx| this.step_row(index, pose, window, cx))
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| div().into_any_element())
            },
            move |rows, to, _, cx| {
                let _ = moved.update(cx, |this, cx| this.move_step(rows[0], to, cx));
            },
        )
        .scrolls(&form.scroll)
        .pin_first(usize::from(form.steps.len() == 1))
        .after(add);
        let unread = ScriptCatalog::latest(cx).is_none();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(column_head(theme).child(field_label(theme, "Scripts")))
            .when(unread, |section| {
                section.child(
                    loading(theme, "setup-scripts-loading", "Loading scripts…")
                        .flex_none()
                        .py(theme.space(1.0))
                        .px(theme.space(4.0)),
                )
            })
            .child(
                v_flex()
                    .relative()
                    .flex_initial()
                    .min_h_0()
                    .child(nav::pane_start(form.scroll.clone()))
                    .child(steps)
                    .child(nav::pane_end())
                    .child(list_fade(theme.popover, -form.scroll.offset().y))
                    .child(Scrollbar::new("setup-steps-scrollbar", form.scroll.clone())),
            )
    }

    fn step_row(
        &self,
        index: usize,
        pose: Pose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = &cx.theme().clone();
        let form = self.setup_form.as_ref()?;
        let step = form.steps.get(index)?;
        let (key, number, count) = (step.key, index + 1, form.steps.len());
        let group = SharedString::from(format!("setup-step-{key}"));
        let carried = form.carry.as_ref().is_some_and(|carry| carry.key == key)
            && step.grip.is_focused(window);
        let resting = pose == Pose::Rest && !carried;
        let focused = step
            .controls()
            .iter()
            .any(|control| control.contains_focused(window, cx));
        let opened = form
            .menu
            .as_ref()
            .is_some_and(|menu| menu.slot == Slot::Step(key));
        let grip = (count > 1).then(|| {
            let ring = nav::keyboard_focused(&step.grip, window, cx);
            let shown = carried || pose == Pose::Lifted || ring;
            let glyph = icon(Icon::GripVertical, theme.muted_foreground);
            let grip =
                div()
                    .id(("step-grip", key))
                    .role(Role::Button)
                    .aria_label(format!("Reorder step {number}"))
                    .aria_toggled(if carried {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .track_focus(&step.grip.clone().tab_stop(true))
                    .on_key_down(cx.listener(move |this, event, window, cx| {
                        this.grip_key(key, event, window, cx)
                    }))
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::OpenHand)
                    .child(on_hover(glyph, &group, shown, resting))
                    .when(ring, |grip| {
                        grip.child(theme.ring_around(theme.ring, theme.radius.small, px(0.0)))
                    });
            (grip, shown)
        });
        let ordinal = div()
            .text_caption(theme.typography)
            .font_features(tabular())
            .text_color(theme.muted_foreground)
            .child(match pose {
                Pose::Sorting { place } => (place + 1).to_string(),
                Pose::Rest | Pose::Lifted => number.to_string(),
            })
            .map(|ordinal| match &grip {
                Some((_, true)) => ordinal.opacity(0.0),
                Some(_) if resting => {
                    ordinal.group_hover(group.clone(), |style| style.opacity(0.0))
                }
                _ => ordinal,
            });
        let name = script_catalog::name(&step.pick.script, cx);
        let missing = form.missing(step);
        let ring = nav::keyboard_focused(&step.script, window, cx);
        let chevron = small_icon(Icon::ChevronDown, theme.muted_foreground);
        let script = Button::new(("step-script", key), format!("Step {number} script"))
            .description(if missing {
                format!("{name}, missing")
            } else {
                name.to_string()
            })
            .variant(Variant::Bare)
            .focus(step.script.clone())
            .flex_1()
            .min_w_0()
            .h_full()
            .p_0()
            .rounded(theme.radius.small)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(theme.space(1.5))
                    .child(div().min_w_0().truncate().child(name))
                    .when(missing, |script| {
                        script.child(
                            div()
                                .flex_none()
                                .text_caption(theme.typography)
                                .text_color(theme.destructive)
                                .child("Missing"),
                        )
                    })
                    .child(on_hover(chevron, &group, opened || ring, resting)),
            );
        let this = cx.weak_entity();
        let presets = form.presets(step, cx).and_then(|presets| {
            presets::menu(
                format!("step-presets-{key}"),
                PresetMenu {
                    label: format!("Step {number} presets").into(),
                    presets,
                    chosen: step.pick.preset,
                    variant: Variant::Ghost,
                    focus: Some(step.preset.clone()),
                },
                theme,
                move |preset, window, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_preset(key, preset, window, cx));
                },
            )
        });
        let remove = Button::icon(
            ("step-remove", key),
            Icon::X,
            format!("Remove step {number}"),
        )
        .size(Size::Small)
        .variant(Variant::Inset)
        .focus(step.remove.clone())
        .when(!focused, |remove| remove.revealed_by(group.clone()))
        .on_click(cx.listener(move |this, _, window, cx| this.remove_step(key, window, cx)));
        Some(
            h_flex()
                .id(("setup-step", key))
                .debug_selector(move || format!("setup-step-{number}"))
                .group(group)
                .role(Role::ListItem)
                .aria_label(format!("Step {number}"))
                .aria_position_in_set(number)
                .aria_size_of_set(count)
                .when(count > 1, |row| {
                    row.aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown")
                        .capture_key_down(cx.listener(move |this, event, window, cx| {
                            this.step_key(key, event, window, cx)
                        }))
                })
                .h(ROW)
                .rounded(theme.radius.small)
                .when(carried, |row| row.bg(theme.accent))
                .when(resting, |row| row.hover(|row| row.bg(theme.ghost_hover())))
                .child(
                    place(theme)
                        .relative()
                        .child(ordinal)
                        .children(grip.map(|(grip, _)| grip)),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr((ROW - theme.layout.control_sm) / 2.0)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.script_popover(Slot::Step(key), script, cx))
                        .children(presets.map(|presets| {
                            h_flex()
                                .flex_initial()
                                .min_w(PRESETS_MIN)
                                .max_w(relative(0.45))
                                .justify_end()
                                .child(presets)
                        }))
                        .child(remove),
                )
                .into_any_element(),
        )
    }
}

const ADD: &str = "setup-add";

fn way(event: &KeyDownEvent) -> Option<isize> {
    match event.keystroke.key.as_str() {
        "up" => Some(-1),
        "down" => Some(1),
        _ => None,
    }
}

fn place(theme: &Theme) -> Div {
    h_flex()
        .flex_none()
        .w(theme.layout.check + theme.space(4.0))
        .h_full()
        .justify_center()
}

fn on_hover(
    glyph: impl IntoElement,
    group: &SharedString,
    shown: bool,
    resting: bool,
) -> impl IntoElement {
    div()
        .flex_none()
        .child(glyph)
        .when(!shown, |glyph| glyph.opacity(0.0))
        .when(!shown && resting, |glyph| {
            glyph.group_hover(group.clone(), |glyph| glyph.opacity(1.0))
        })
}

fn setup_title(
    theme: &Theme,
    form: &SetupForm,
    window: &Window,
    cx: &mut Context<Manager>,
) -> AnyElement {
    if form.hides_name(cx) {
        return h_flex()
            .items_baseline()
            .gap(theme.space(2.0))
            .child(div().min_w_0().truncate().children(form.saved_name(cx)))
            .child(
                div()
                    .flex_none()
                    .text_caption(theme.typography)
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.muted_foreground)
                    .child("The real name is hidden while Redact is on"),
            )
            .into_any_element();
    }
    let focus = form.name.focus_handle(cx);
    let resting = !focus.is_focused(window) && !form.name.read(cx).text().is_empty();
    h_flex()
        .id("setup-title")
        .debug_selector(|| "setup-title".into())
        .gap(theme.space(1.5))
        .cursor(CursorStyle::IBeam)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx);
            window.prevent_default();
        })
        .child(form.name.clone())
        .when(resting, |title| {
            title.child(small_icon(Icon::Pencil, theme.muted_foreground))
        })
        .into_any_element()
}

fn launch_section(theme: &Theme, launch: Launch, cx: &mut Context<Manager>) -> Div {
    let option = |id: &'static str, label: &'static str, on, set: fn(&mut Launch, bool)| {
        let state = if on {
            CheckedState::Checked
        } else {
            CheckedState::Unchecked
        };
        Checkbox::new(id, label, state).on_toggle(with(cx, move |this, on, cx| {
            this.change_setup_form(cx, |form, _| set(&mut form.launch, on))
        }))
    };
    v_flex()
        .flex_none()
        .gap(theme.space(1.0))
        .pt(theme.space(2.5))
        .px(theme.space(4.0))
        .pb(theme.space(3.0))
        .border_t_1()
        .border_color(theme.border)
        .child(field_label(theme, "On your Mac"))
        .child(
            h_flex()
                .flex_wrap()
                .gap_x(theme.space(4.0))
                .gap_y(theme.space(1.0))
                .child(option(
                    "setup-new-window",
                    "Open in a new window",
                    launch.new_window,
                    |launch, on| launch.new_window = on,
                ))
                .child(option(
                    "setup-grid",
                    "Show in grid view",
                    launch.grid,
                    |launch, on| launch.grid = on,
                )),
        )
}
