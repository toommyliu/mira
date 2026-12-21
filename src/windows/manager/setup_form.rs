use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    StyledExt as _, Theme, h_flex,
    primitives::{
        Button, Checkbox, CheckedState, Dialog, Field, Icon, Input, InputEvent, Select,
        button::{Size, Variant},
    },
    v_flex,
};
use uuid::Uuid;

use super::{
    Manager, Page, Scope, Topic, common_script, input, last_entry,
    picker::{self, Picker},
    with,
};
use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Launch, SetupId},
    },
    fleet::commands::{self, ScriptRef, SetupDraft, SetupMemberDraft},
    script_inputs,
    tabs::script_catalog,
    windows::file_panel,
};

const WIDTH: gpui::Pixels = px(560.0);

pub(super) struct SetupForm {
    pub(super) open: bool,
    pub(super) setup: Option<SetupId>,
    pub(super) name: Entity<Input>,
    pub(super) script: Option<PathBuf>,
    pub(super) preset: Option<Uuid>,
    pub(super) members: Vec<MemberDraft>,
    pub(super) launch: Launch,
    pub(super) picking: Option<Picking>,
    pub(super) cursor: Option<AccountId>,
    pub(super) error: Option<SharedString>,
    saving: bool,
    _name: Subscription,
}

pub(super) struct Picking {
    slot: Slot,
    picker: Picker,
}

#[derive(Clone)]
pub(super) struct MemberDraft {
    pub(super) account: AccountId,
    pub(super) script: Option<PathBuf>,
    preset: Option<Uuid>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Slot {
    Default,
    Member(AccountId),
}

const MEMBER: &str = "setup-member";

struct Draft {
    setup: Option<SetupId>,
    name: String,
    script: Option<PathBuf>,
    preset: Option<Uuid>,
    members: Vec<MemberDraft>,
    launch: Launch,
}

impl Manager {
    fn setup_form_with(&mut self, draft: Draft, cx: &mut Context<Self>) {
        let Draft {
            setup,
            name,
            script,
            preset,
            members,
            launch,
        } = draft;
        let name = input(name, |cx| Input::new("Setup name", cx), cx);
        let submit = cx.subscribe(&name, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Submitted => this.save_setup_form(cx),
            InputEvent::Changed => {
                if let Some(form) = &mut this.setup_form
                    && form.error.take().is_some()
                {
                    cx.notify();
                }
            }
        });
        self.setup_form = Some(SetupForm {
            open: true,
            setup,
            name,
            script,
            preset,
            members,
            launch,
            picking: None,
            cursor: None,
            error: None,
            saving: false,
            _name: submit,
        });
        cx.notify();
    }

    pub(super) fn new_setup(&mut self, cx: &mut Context<Self>) {
        let marked = self.marked_accounts(cx);
        let fleet = self.fleet.read(cx).snapshot().clone();
        let scripts: Vec<PathBuf> = marked
            .iter()
            .filter_map(|account| last_entry(fleet.presence(&account.id())?))
            .map(Path::to_path_buf)
            .collect();
        let members = marked
            .iter()
            .map(|account| MemberDraft {
                account: account.id(),
                script: None,
                preset: None,
            })
            .collect();
        self.setup_form_with(
            Draft {
                setup: None,
                name: String::new(),
                script: common_script(&scripts),
                preset: None,
                members,
                launch: Launch::default(),
            },
            cx,
        );
    }

    pub(super) fn edit_setup(&mut self, id: SetupId, cx: &mut Context<Self>) {
        let Some(setup) = AccountsStore::read(cx).setup(id).cloned() else {
            return;
        };
        let members = setup
            .members
            .iter()
            .map(|member| MemberDraft {
                account: member.id(),
                script: member.assignment.as_ref().map(|a| a.script.clone()),
                preset: member.assignment.as_ref().and_then(|a| a.preset),
            })
            .collect();
        self.setup_form_with(
            Draft {
                setup: Some(id),
                name: setup.name,
                script: setup.script,
                preset: setup.preset,
                members,
                launch: setup.launch,
            },
            cx,
        );
    }

    fn close_setup_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.setup_form {
            form.open = false;
            cx.notify();
        }
    }

    pub(super) fn start_picking(&mut self, slot: Slot, cx: &mut Context<Self>) {
        let Some(form) = &mut self.setup_form else {
            return;
        };
        let current = match &slot {
            Slot::Default => form.script.clone(),
            Slot::Member(id) => form
                .members
                .iter()
                .find(|member| member.account == *id)
                .and_then(|member| member.script.clone()),
        };
        form.picking = Some(Picking {
            slot,
            picker: Picker::new(current, cx),
        });
        cx.notify();
    }

    pub(super) fn pick_setup_script(&mut self, script: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(form) = &mut self.setup_form else {
            return;
        };
        match form.picking.take().map(|picking| picking.slot) {
            Some(Slot::Default) => {
                if form.script != script {
                    form.preset = None;
                }
                form.script = script;
            }
            Some(Slot::Member(id)) => {
                if let Some(member) = form.members.iter_mut().find(|member| member.account == id)
                    && member.script != script
                {
                    member.script = script;
                    member.preset = None;
                }
            }
            None => {}
        }
        form.error = None;
        cx.notify();
    }

    fn browse_setup_script(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.pick_setup_script(Some(script), cx));
        })
        .detach();
    }

    pub(super) fn include_member(&mut self, id: AccountId, on: bool, cx: &mut Context<Self>) {
        let Some(form) = &mut self.setup_form else {
            return;
        };
        let at = form.members.iter().position(|member| member.account == id);
        match (on, at) {
            (true, None) => form.members.push(MemberDraft {
                account: id.clone(),
                script: None,
                preset: None,
            }),
            (false, Some(at)) => {
                form.members.remove(at);
            }
            _ => {}
        }
        form.cursor = on.then_some(id);
        cx.notify();
    }

    pub(super) fn move_setup_member(&mut self, at: usize, by: isize, cx: &mut Context<Self>) {
        let Some(form) = &mut self.setup_form else {
            return;
        };
        let Some(to) = at
            .checked_add_signed(by)
            .filter(|to| *to < form.members.len())
        else {
            return;
        };
        let member = form.members.remove(at);
        form.cursor = Some(member.account.clone());
        form.members.insert(to, member);
        cx.notify();
    }

    pub(super) fn step_member(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(form) = self
            .setup_form
            .as_ref()
            .filter(|form| form.picking.is_none())
        else {
            return false;
        };
        let Some(at) = form.cursor.as_ref().and_then(|cursor| {
            form.members
                .iter()
                .position(|member| member.account == *cursor)
        }) else {
            return false;
        };
        self.move_setup_member(at, by, cx);
        true
    }

    pub(super) fn save_setup_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .setup_form
            .as_mut()
            .filter(|form| form.open && !form.saving)
        else {
            return;
        };
        let draft = SetupDraft {
            name: form.name.read(cx).text().to_owned(),
            script: form.script.clone().map(ScriptRef::Path),
            preset: form.preset,
            members: form
                .members
                .iter()
                .map(|member| SetupMemberDraft {
                    account: member.account.clone(),
                    assignment: member
                        .script
                        .clone()
                        .map(|script| (ScriptRef::Path(script), member.preset)),
                })
                .collect(),
            launch: form.launch,
        };
        if let Some(script) = form.script.clone() {
            self.remember(&script, cx);
        }
        let Some(form) = &mut self.setup_form else {
            return;
        };
        form.saving = true;
        let editing = form.setup;
        cx.spawn(async move |this, cx| {
            let saved = match editing {
                Some(id) => commands::update_setup(id, draft, None, cx)
                    .await
                    .map(|()| id),
                None => commands::create_setup(draft, None, cx).await,
            };
            this.update(cx, |this, cx| {
                let Some(form) = &mut this.setup_form else {
                    return;
                };
                form.saving = false;
                match saved {
                    Ok(id) => {
                        form.open = false;
                        this.settle(Topic::Edits);
                        if editing.is_none() {
                            this.set_page(Page::Overview(Scope::Setup(id)), cx);
                        }
                    }
                    Err(error) => form.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn script_button(
        &self,
        id: SharedString,
        script: Option<&PathBuf>,
        empty: &'static str,
        slot: Slot,
        cx: &mut Context<Self>,
    ) -> Button {
        let label = script.map_or_else(|| empty.into(), |script| script_catalog::name(script, cx));
        Button::new(id, label)
            .variant(Variant::Outline)
            .on_click(cx.listener(move |this, _, _, cx| this.start_picking(slot.clone(), cx)))
    }

    fn members_list(&self, form: &SetupForm, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let typography = theme.typography;
        let accounts = AccountsStore::read(cx).accounts().to_vec();
        let count = form.members.len();
        let mut included = Vec::new();
        for (at, member) in form.members.iter().enumerate() {
            let Some(account) = accounts
                .iter()
                .find(|account| account.id() == member.account)
            else {
                continue;
            };
            let id = member.account.clone();
            let toggled = id.clone();
            let focused = form.cursor.as_ref() == Some(&id);
            let override_button = self
                .script_button(
                    SharedString::from(format!("member-script-{}", account.username)),
                    member.script.as_ref(),
                    "Default script",
                    Slot::Member(id.clone()),
                    cx,
                )
                .variant(Variant::Ghost)
                .size(Size::XSmall)
                .when(member.script.is_none() && !focused, |button| {
                    button.revealed_by(MEMBER)
                });
            let mover = |glyph: Icon, label: &'static str, by: isize, disabled: bool| {
                Button::icon(
                    SharedString::from(format!("member-{label}-{}", account.username)),
                    glyph,
                    format!("{label} {}", account.name),
                )
                .variant(Variant::Ghost)
                .size(Size::XSmall)
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, _, cx| this.move_setup_member(at, by, cx)))
            };
            included.push(
                h_flex()
                    .id(SharedString::from(format!("member-{}", account.username)))
                    .group(MEMBER)
                    .gap(theme.space(1.0))
                    .px(theme.space(1.0))
                    .rounded(theme.radius.control)
                    .when(focused, |row| row.bg(theme.secondary))
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |this, _, _, cx| {
                            if let Some(form) = &mut this.setup_form {
                                form.cursor = Some(id.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .child(
                        div().flex_1().min_w_0().child(
                            Checkbox::new(
                                SharedString::from(format!("member-on-{}", account.username)),
                                account.name.clone(),
                                CheckedState::Checked,
                            )
                            .on_toggle(with(
                                cx,
                                move |this, on: bool, cx| {
                                    this.include_member(toggled.clone(), on, cx)
                                },
                            )),
                        ),
                    )
                    .child(override_button)
                    .child(mover(Icon::ChevronUp, "Move up", -1, at == 0))
                    .child(mover(Icon::ChevronDown, "Move down", 1, at + 1 == count))
                    .into_any_element(),
            );
        }
        let left_out: Vec<AnyElement> = accounts
            .iter()
            .filter(|account| {
                !form
                    .members
                    .iter()
                    .any(|member| member.account == account.id())
            })
            .map(|account| {
                let id = account.id();
                div()
                    .px(theme.space(1.0))
                    .child(
                        Checkbox::new(
                            SharedString::from(format!("member-on-{}", account.username)),
                            account.name.clone(),
                            CheckedState::Unchecked,
                        )
                        .on_toggle(with(cx, move |this, on: bool, cx| {
                            this.include_member(id.clone(), on, cx)
                        })),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap(theme.space(0.5))
            .child(
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .pb(theme.space(1.0))
                    .child(
                        "Accounts launch in this order. Press Option and an arrow key to move \
                         the selected one.",
                    ),
            )
            .children(included)
            .when(!left_out.is_empty() && count > 0, |list| {
                list.child(div().h(px(1.0)).my(theme.space(1.0)).bg(theme.border))
            })
            .children(left_out)
            .into_any_element()
    }

    pub(super) fn setup_dialog(
        &self,
        form: &SetupForm,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let typography = theme.typography;
        let close = cx.listener(|this, _: &(), _, cx| {
            let picking = this
                .setup_form
                .as_ref()
                .is_some_and(|form| form.picking.is_some());
            if picking {
                if let Some(form) = &mut this.setup_form {
                    form.picking = None;
                }
                cx.notify();
            } else {
                this.close_setup_form(cx);
            }
        });
        if let Some(picking) = &form.picking {
            let height = (window.viewport_size().height - px(220.0)).clamp(px(180.0), px(420.0));
            let picker = self.picker(
                &picking.picker,
                "setup-scripts",
                theme,
                |this| {
                    let picking = this.setup_form.as_mut()?.picking.as_mut()?;
                    Some(&mut picking.picker)
                },
                |this, path, _, cx| this.pick_setup_script(Some(path), cx),
                cx,
            );
            let member = matches!(picking.slot, Slot::Member(_));
            return Dialog::new("setup-form", form.open, "Choose a script")
                .width(WIDTH)
                .body(div().h(height).child(picker))
                .footer_start_slot(
                    h_flex()
                        .gap(theme.space(2.0))
                        .child(
                            Button::new("setup-browse", "Browse file…")
                                .variant(Variant::Ghost)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browse_setup_script(window, cx)
                                })),
                        )
                        .when(member, |row| {
                            row.child(
                                Button::new("setup-use-default", "Use default script")
                                    .variant(Variant::Ghost)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_setup_script(None, cx)
                                    })),
                            )
                        }),
                )
                .action(Button::new("setup-pick-back", "Back").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(form) = &mut this.setup_form {
                            form.picking = None;
                        }
                        cx.notify();
                    },
                )))
                .on_close(move |window, cx| close(&(), window, cx));
        }
        let presets: Vec<(Uuid, SharedString)> = form
            .script
            .as_deref()
            .and_then(|script| script_inputs::inputs(script, cx))
            .map(|inputs| {
                inputs
                    .presets
                    .iter()
                    .map(|preset| (preset.id, preset.name.clone().into()))
                    .collect()
            })
            .unwrap_or_default();
        let preset = (!presets.is_empty()).then(|| {
            let ids: Vec<Option<Uuid>> = std::iter::once(None)
                .chain(presets.iter().map(|(id, _)| Some(*id)))
                .collect();
            let options: Vec<SharedString> = std::iter::once("Saved values".into())
                .chain(presets.iter().map(|(_, name)| name.clone()))
                .collect();
            let selected = ids.iter().position(|id| *id == form.preset);
            Field::new(
                "Preset",
                Select::new("setup-preset", "Preset", options, selected)
                    .full_width()
                    .on_select(with(cx, move |this, index: usize, cx| {
                        if let Some(form) = &mut this.setup_form {
                            form.preset = ids[index];
                        }
                        cx.notify();
                    })),
            )
        });
        let script = self.script_button(
            "setup-script".into(),
            form.script.as_ref(),
            "Choose a script",
            Slot::Default,
            cx,
        );
        let script_path = form.script.as_ref().map(|script| {
            picker::about(script, cx)
                .and_then(|entry| entry.description)
                .unwrap_or_else(|| crate::windows::scripts::home_relative(script))
        });
        let toggle = |id: &'static str, label: &'static str, on: bool, flip: fn(&mut Launch)| {
            Checkbox::new(
                id,
                label,
                if on {
                    CheckedState::Checked
                } else {
                    CheckedState::Unchecked
                },
            )
            .on_toggle(with(cx, move |this, _: bool, cx| {
                if let Some(form) = &mut this.setup_form {
                    flip(&mut form.launch);
                }
                cx.notify();
            }))
        };
        let body = v_flex()
            .gap(theme.space(4.0))
            .child(Field::new("Name", form.name.clone()))
            .child(Field::new(
                "Default script",
                v_flex()
                    .gap(theme.space(1.0))
                    .items_start()
                    .child(script)
                    .children(script_path.map(|path| {
                        div()
                            .max_w_full()
                            .truncate()
                            .text_caption(typography)
                            .text_color(theme.muted_foreground)
                            .child(path)
                    })),
            ))
            .children(preset)
            .child(Field::new(
                "Open as",
                v_flex()
                    .gap(theme.space(1.0))
                    .child(toggle(
                        "setup-new-window",
                        "Open in a new window",
                        form.launch.new_window,
                        |launch| launch.new_window = !launch.new_window,
                    ))
                    .child(toggle(
                        "setup-grid",
                        "Show in grid view",
                        form.launch.grid,
                        |launch| launch.grid = !launch.grid,
                    )),
            ))
            .child(Field::new("Accounts", self.members_list(form, theme, cx)))
            .children(form.error.clone().map(|error| {
                div()
                    .text_size(typography.secondary)
                    .text_color(theme.destructive)
                    .child(error)
            }));
        let title = if form.setup.is_some() {
            "Edit setup"
        } else {
            "New setup"
        };
        let save = if form.setup.is_some() {
            "Save"
        } else {
            "Create setup"
        };
        let editing = form.setup;
        Dialog::new("setup-form", form.open, title)
            .width(WIDTH)
            .body(body)
            .when_some(editing, |dialog, id| {
                dialog.footer_start_slot(
                    Button::new("setup-delete", "Delete setup…")
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(move |this, _, _, cx| this.ask_delete(id, cx))),
                )
            })
            .action(
                Button::new("setup-cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.close_setup_form(cx))),
            )
            .action(
                Button::new("setup-save", save)
                    .variant(Variant::Primary)
                    .busy(form.saving)
                    .on_click(cx.listener(|this, _, _, cx| this.save_setup_form(cx))),
            )
            .on_close(move |window, cx| close(&(), window, cx))
    }
}
