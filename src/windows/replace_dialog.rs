use std::path::PathBuf;

use gpui::{Context, Window, prelude::FluentBuilder as _};
use mira_ui::primitives::{
    Button, Checkbox, CheckedState, Dialog, DialogBackdrop, DialogFocus, button::Variant,
};

use super::{PlayerView, client::choose_script};
use crate::{
    settings,
    tabs::{script::ScriptHost as _, script_catalog},
};

pub(super) struct Replaced {
    pub(super) running: Option<PathBuf>,
    pub(super) queue: bool,
}

pub(super) struct Replacing {
    pub(super) open: bool,
    pub(super) focus: DialogFocus,
    replaced: Replaced,
}

impl PlayerView {
    pub(super) fn replaced(&self) -> Option<Replaced> {
        let status = self.script.status();
        let shown = status.shown.as_ref().filter(|_| !status.can_run);
        let running = shown.map(|shown| shown.entry.clone());
        let queue = status.playing;
        (running.is_some() || queue).then_some(Replaced { running, queue })
    }

    pub(super) fn ask_to_replace(&mut self, replaced: Replaced, cx: &mut Context<Self>) {
        self.script_ui.replacing = Some(Replacing {
            open: true,
            focus: DialogFocus::new(cx).returning_to(self.focus.clone()),
            replaced,
        });
        cx.notify();
    }

    pub(super) fn recheck_replace(&mut self) {
        let replacing = self.script_ui.replacing.as_ref();
        if !replacing.is_some_and(|it| it.open) {
            return;
        }
        let current = self.replaced().filter(|_| !self.closing());
        let Some(replacing) = &mut self.script_ui.replacing else {
            return;
        };
        match current {
            Some(current) if current.running == replacing.replaced.running => {
                replacing.replaced = current;
            }
            _ => replacing.open = false,
        }
    }

    fn confirm_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_replace(cx) {
            choose_script(cx.entity(), settings::start_replacements(cx), window, cx);
        }
    }

    fn dismiss_replace(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.script_ui.replacing.as_mut().map(|it| &mut it.open);
        let was_open = open.is_some_and(std::mem::take);
        if was_open {
            cx.notify();
        }
        was_open
    }

    pub(super) fn replace_dialog(
        &self,
        over: Option<DialogBackdrop>,
        cx: &mut Context<Self>,
    ) -> Option<Dialog> {
        let replacing = self.script_ui.replacing.as_ref()?;
        let dismiss = cx.weak_entity();
        let toggled = cx.weak_entity();
        let Replaced { running, queue } = &replacing.replaced;
        let running = running
            .as_ref()
            .map(|entry| script_catalog::name(entry, cx));
        let (title, description, action) = match (&running, *queue) {
            (Some(name), false) => (
                format!("Replace {name}?"),
                format!("{name} keeps running until you choose a file to load in its place."),
                "Replace script…",
            ),
            (Some(name), true) => (
                format!("Replace {name}?"),
                format!(
                    "{name} keeps running until you choose a file. Then it stops and the queue pauses."
                ),
                "Replace script…",
            ),
            (None, _) => (
                "Pause the queue?".to_owned(),
                "The queue pauses once you choose a file to load.".to_owned(),
                "Choose a file…",
            ),
        };
        let start = if settings::start_replacements(cx) {
            CheckedState::Checked
        } else {
            CheckedState::Unchecked
        };
        Some(
            Dialog::new(("replace-script", cx.entity_id()), replacing.open, title)
                .alert()
                .when_some(over, Dialog::over)
                .focus(replacing.focus.clone())
                .description(description)
                .footer_start_slot(
                    Checkbox::new("replace-script-start", "Run it once it loads", start).on_toggle(
                        move |on, _, cx| {
                            settings::set_start_replacements(on, cx);
                            toggled.update(cx, |_, cx| cx.notify()).ok();
                        },
                    ),
                )
                .action(
                    Button::new("replace-script-cancel", "Cancel")
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_replace(cx);
                        })),
                )
                .action(
                    Button::new("replace-script-confirm", action)
                        .variant(Variant::Primary)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_replace(window, cx)),
                        ),
                )
                .on_close(move |_, cx| {
                    dismiss
                        .update(cx, |this, cx| {
                            this.dismiss_replace(cx);
                        })
                        .ok();
                }),
        )
    }
}
