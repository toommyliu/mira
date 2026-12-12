use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, Tone, h_flex, nav,
    primitives::{
        Alert, Button, Dialog, Progress, Toast, Toaster,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{PackageDialogs, PackageEvent, WIDTH, note};
use crate::packages::{self, Failure, Installed, SkuaInstall, SupportStatus, Transfer};

const WARNING: &str = "C# scripts run with your account’s permissions.";

pub(super) struct Setup {
    target: SkuaInstall,
    phase: Phase,
    focus_action: bool,
}

enum Phase {
    Confirm,
    Running {
        transfer: Transfer,
        cancelled: bool,
        _work: Task<()>,
    },
    Retry {
        title: &'static str,
        error: Option<SharedString>,
    },
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1000.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}

fn support_detail(status: &SupportStatus) -> String {
    match status {
        SupportStatus::Missing(bytes) | SupportStatus::Damaged(bytes) => {
            format!("C# support by Mira · {}", size(*bytes))
        }
        SupportStatus::Checking => "Checking C# support by Mira…".into(),
        SupportStatus::Ready => "C# support by Mira · Ready".into(),
        SupportStatus::Legacy => "Requires .NET 10 or later.".into(),
        SupportStatus::Unavailable(_) => "C# support by Mira · Unavailable".into(),
    }
}

pub(super) fn description(target: SkuaInstall, status: &SupportStatus) -> SharedString {
    let scripts = match target {
        SkuaInstall::Collection => "Skua scripts by auqw. ",
        SkuaInstall::Support => "",
    };
    let detail = support_detail(status);
    let suffix = match status {
        SupportStatus::Missing(_) | SupportStatus::Damaged(_) => " download.",
        SupportStatus::Ready | SupportStatus::Unavailable(_) => ".",
        SupportStatus::Legacy | SupportStatus::Checking => "",
    };
    format!("{scripts}{detail}{suffix} {WARNING}").into()
}

pub(super) fn unavailable(support: &SupportStatus) -> Option<Alert> {
    let SupportStatus::Unavailable(error) = support else {
        return None;
    };
    Some(
        Alert::new("support-error", Tone::Danger, "Skua C# support unavailable")
            .body(error.clone()),
    )
}

fn setup_progress(transfer: Transfer, theme: &Theme) -> impl IntoElement + use<> {
    let component = if transfer.scripts {
        "Skua scripts"
    } else {
        "C# support"
    };
    let stage = if transfer.verifying {
        "Verifying"
    } else if transfer.received > 0 {
        "Downloading"
    } else {
        "Checking"
    };
    let fraction = transfer
        .total
        .map(|total| transfer.received as f32 / total as f32);
    let detail = match transfer.total {
        Some(total) => Some(format!("{} of {}", size(transfer.received), size(total))),
        None if transfer.received > 0 => Some(size(transfer.received)),
        _ => None,
    };
    let progress = Progress::new("skua-progress", format!("{stage} {component}…"), fraction)
        .when_some(detail, |bar, detail| bar.detail(detail));
    v_flex()
        .gap(theme.space(2.0))
        .child(progress)
        .when(transfer.support_bytes > 0, |body| {
            let summary = match transfer.total {
                Some(total) => format!(
                    "C# support ready · {} total download",
                    size(total + transfer.support_bytes)
                ),
                None => "C# support ready".to_owned(),
            };
            body.child(note(summary, true, theme))
        })
}

fn failure_title(scripts: bool) -> &'static str {
    if scripts {
        "Couldn’t install Skua scripts"
    } else {
        "Couldn’t set up C# support"
    }
}

impl PackageDialogs {
    pub(in crate::ruffle_view) fn open_support(&mut self, cx: &mut Context<Self>) {
        self.setup = Some(Setup {
            target: SkuaInstall::Support,
            phase: Phase::Confirm,
            focus_action: false,
        });
        cx.notify();
    }

    pub(super) fn start_skua(&mut self, target: SkuaInstall, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        let Some(mut progress) = packages::packages(cx)
            .update(cx, |state, cx| state.start_skua(target, owner.into(), cx))
        else {
            return;
        };
        self.install = None;
        let work = cx.spawn(async move |this, cx| {
            while progress.changed().await.is_ok() {
                let current = *progress.borrow_and_update();
                let _ = this.update(cx, |this, cx| {
                    if let Some(Setup {
                        phase: Phase::Running { transfer, .. },
                        ..
                    }) = &mut this.setup
                    {
                        *transfer = current;
                        cx.notify();
                    }
                });
            }
        });
        self.setup = Some(Setup {
            target,
            phase: Phase::Running {
                transfer: Transfer::default(),
                cancelled: false,
                _work: work,
            },
            focus_action: true,
        });
        cx.notify();
    }

    fn retry_skua(
        &mut self,
        target: SkuaInstall,
        title: &'static str,
        error: Option<SharedString>,
    ) {
        self.setup = Some(Setup {
            target,
            phase: Phase::Retry { title, error },
            focus_action: true,
        });
    }

    fn dismiss_skua(&mut self, cx: &mut Context<Self>) {
        if let Some(Setup {
            phase: Phase::Running { cancelled, .. },
            target,
            ..
        }) = &mut self.setup
            && !*cancelled
        {
            packages::packages(cx).update(cx, |state, _| state.cancel_skua(*target));
            *cancelled = true;
        } else {
            self.setup = None;
        }
        cx.notify();
    }

    pub(super) fn report_skua(toasts: &Entity<Toaster>, cx: &mut App) {
        let Some((result, scripts)) =
            packages::packages(cx).update(cx, |state, _| state.take_skua_notice())
        else {
            return;
        };
        let toast = match result {
            Ok(installed) => {
                Toast::new(format!("Installed {}", installed.name)).tone(Tone::Success)
            }
            Err(Failure::AlreadyInstalled(_)) => Toast::new("Already installed"),
            Err(Failure::Other(error)) => Toast::new(failure_title(scripts))
                .body(error)
                .tone(Tone::Danger),
        };
        Toaster::push(toasts, toast, cx);
    }

    pub(super) fn finish_skua(
        &mut self,
        finished: &packages::SkuaFinished,
        cx: &mut Context<Self>,
    ) {
        Self::report_skua(&self.toasts, cx);
        let changed =
            std::mem::take(&mut self.skua_changed) || matches!(finished.collection, Some(Ok(_)));
        let selected = self.complete_setup(finished, cx);
        if let Some(root) = selected {
            cx.emit(PackageEvent::Installed(root));
        } else if changed {
            cx.emit(PackageEvent::Changed);
        }
    }

    fn complete_setup(
        &mut self,
        finished: &packages::SkuaFinished,
        cx: &mut Context<Self>,
    ) -> Option<std::path::PathBuf> {
        let Setup {
            target,
            phase: Phase::Running { cancelled, .. },
            ..
        } = *self.setup.as_ref()?
        else {
            return None;
        };
        self.setup = None;
        cx.notify();
        match finished.result(target) {
            None => {
                let title = if target == SkuaInstall::Collection {
                    "Skua script installation cancelled."
                } else {
                    "C# support setup cancelled."
                };
                self.retry_skua(target, title, None);
            }
            Some(_) if cancelled => {}
            Some(Ok(Installed { name, root, .. })) => {
                Toaster::push(
                    &self.toasts,
                    Toast::new(format!("Installed {name}")).tone(Tone::Success),
                    cx,
                );
                return (target == SkuaInstall::Collection).then(|| root.clone());
            }
            Some(Err(Failure::AlreadyInstalled(root))) => return Some(root.clone()),
            Some(Err(Failure::Other(error))) => {
                self.retry_skua(
                    target,
                    failure_title(finished.scripts),
                    Some(error.clone().into()),
                );
            }
        }
        None
    }

    pub(super) fn skua_entry(
        scripts: bool,
        link: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = packages::packages(cx).read(cx);
        let theme = cx.theme();
        let support = state.support();
        let busy = state.activity().is_some();
        let action = support.action();
        let install = |target, label| {
            Button::new(
                if target == SkuaInstall::Support {
                    "install-support"
                } else {
                    "install-skua"
                },
                label,
            )
            .size(Size::Small)
            .description(description(target, support))
            .disabled(busy || !support.can_install())
            .on_click(cx.listener(move |this, _, _, cx| this.start_skua(target, cx)))
        };
        v_flex()
            .gap(theme.space(1.0))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_title(theme.typography).child("Skua"))
                    .when(!scripts && !link, |row| {
                        row.child(install(SkuaInstall::Collection, "Install Skua"))
                    })
                    .when(scripts && !link, |row| {
                        row.when_some(action, |row, label| {
                            row.child(install(SkuaInstall::Support, label))
                        })
                    }),
            )
            .child(note(
                if scripts {
                    "Scripts by auqw · Kept as is"
                } else {
                    "Scripts by auqw"
                },
                true,
                theme,
            ))
            .child(note(support_detail(support), true, theme))
            .child(note(WARNING, true, theme))
            .when(!scripts && action.is_some(), |entry| {
                entry.child(
                    h_flex()
                        .justify_between()
                        .child(note("For local scripts only", true, theme))
                        .child(install(
                            SkuaInstall::Support,
                            if matches!(support, SupportStatus::Missing(_)) {
                                "Install C# support"
                            } else {
                                "Repair C# support"
                            },
                        )),
                )
            })
            .when_some(state.support_error(), |entry, error| {
                entry.child(
                    Alert::new("support-error", Tone::Danger, "C# support").body(error.to_owned()),
                )
            })
    }

    pub(super) fn setup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let setup = self.setup.as_mut().unwrap();
        let target = setup.target;
        let busy = packages::packages(cx).read(cx).activity().is_some();
        let running = matches!(setup.phase, Phase::Running { .. });
        let title = if target == SkuaInstall::Support {
            "C# support"
        } else {
            "Skua setup"
        };
        let dialog = Dialog::new("install-package", true, title)
            .width(px(WIDTH))
            .on_close({
                let this = cx.weak_entity();
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.dismiss_skua(cx));
                }
            });
        let focus = nav::focus_handle("setup-focus", window, cx);
        if setup.focus_action && (running || !busy) {
            setup.focus_action = false;
            let focus = focus.clone();
            window.defer(cx, move |window, cx| nav::focus_first(&focus, window, cx));
        }
        let state = packages::packages(cx).read(cx);
        let dismiss = |id, label| {
            Button::new(id, label).on_click(cx.listener(|this, _, _, cx| this.dismiss_skua(cx)))
        };
        let primary = |button| div().track_focus(&focus).child(button);
        if !running && let Some(alert) = unavailable(state.support()) {
            return dialog
                .body(alert)
                .default_action(primary(dismiss("setup-action", "Close")));
        }
        let action = |label| {
            Button::new("setup-action", label)
                .description(description(target, state.support()))
                .variant(Variant::Primary)
                .disabled(busy || !state.support().can_install())
                .on_click(cx.listener(move |this, _, _, cx| this.start_skua(target, cx)))
        };
        match &setup.phase {
            Phase::Confirm => dialog
                .description(format!(
                    "Your scripts and local edits stay in place. {WARNING}"
                ))
                .body(note(support_detail(state.support()), true, cx.theme()))
                .action(dismiss("cancel-setup", "Cancel"))
                .default_action(action(
                    state.support().action().unwrap_or("Install C# support"),
                )),
            Phase::Running {
                transfer,
                cancelled,
                ..
            } => dialog
                .alert()
                .body(setup_progress(*transfer, cx.theme()))
                .default_action(primary(dismiss(
                    "cancel-setup",
                    if *cancelled { "Close" } else { "Cancel" },
                ))),
            Phase::Retry { title, error } => dialog
                .body(match error {
                    Some(error) => Alert::new("setup-error", Tone::Danger, *title)
                        .body(error.clone())
                        .into_any_element(),
                    None => crate::ruffle_view::inputs_form::status_text("setup-cancelled", *title)
                        .into_any_element(),
                })
                .action(dismiss("cancel-setup", "Close"))
                .default_action(primary(action("Retry"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::tests::{dialogs, open_host};
    use super::*;
    use crate::packages::SkuaFixture;
    use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};

    fn press(cx: &mut VisualTestContext, keys: &'static str) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            cx.run_until_parked();
        }
    }

    fn open<'a>(
        fixture: &SkuaFixture,
        cx: &'a mut TestAppContext,
    ) -> (Entity<PackageDialogs>, &'a mut VisualTestContext) {
        fixture.init(cx);
        cx.update(mira_ui::init);
        let (dialogs, cx) =
            cx.add_window_view(|window, cx| PackageDialogs::new(Toaster::new(window, cx), cx));
        cx.run_until_parked();
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let input = &dialogs.read(cx).install.as_ref().unwrap().link;
            assert!(input.focus_handle(cx).is_focused(window));
        });
        assert!(fixture.requests().is_empty());
        (dialogs, cx)
    }

    #[gpui::test]
    fn local_support_leaves_scripts_alone_and_a_link_reuses_it(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        press(cx, "tab tab tab enter");
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fixture.requests().len(), 2);
        assert!(!scripts.exists());
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        let link = dialogs.read_with(cx, |dialogs, _| {
            dialogs.install.as_ref().unwrap().link.clone()
        });
        link.update(cx, |input, cx| {
            input.set_text("github.com/AUQW/scripts", cx)
        });
        press(cx, "enter");
        assert!(scripts.join("Example.cs").exists());
        assert_eq!(fixture.requests().len(), 5);
        let receipt = scripts.join(packages::RECEIPT);
        let original = fs::read(&receipt).unwrap();
        fs::write(scripts.join("Example.cs"), "edits").unwrap();
        fs::remove_file(runner.ready().unwrap().unwrap()).unwrap();
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        press(cx, "tab tab enter");
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fs::read(receipt).unwrap(), original);
        assert_eq!(fs::read(scripts.join("Example.cs")).unwrap(), b"edits");
        assert_eq!(fixture.requests()[5..], fixture.requests()[..2]);
    }

    #[gpui::test]
    fn replacing_scripts_refreshes_the_library_once_with_or_without_repair(
        cx: &mut TestAppContext,
    ) {
        for repair in [false, true] {
            let fixture = SkuaFixture::new();
            let runner = fixture.runner();
            fixture.scripts();
            let (dialogs, cx) = open(&fixture, cx);
            press(cx, "tab tab enter");
            let root = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
            if repair {
                fs::remove_file(runner.ready().unwrap().unwrap()).unwrap();
            }
            fixture.newer_scripts();
            let mut events = cx.events::<PackageEvent, _>(&dialogs);
            dialogs.update(cx, |dialogs, cx| {
                dialogs.update(root.clone(), "Skua".into(), false, cx)
            });
            cx.run_until_parked();
            assert!(runner.ready().unwrap().is_some());
            let receipt = packages::Receipt::read(&root).unwrap().unwrap();
            assert_eq!(receipt.commit.as_str(), "b".repeat(40));
            assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
            assert!(events.try_recv().is_err());
        }
    }

    #[gpui::test]
    fn finishing_a_legacy_install_preserves_even_incomplete_scripts(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        press(cx, "tab tab enter");
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        let receipt = scripts.join(packages::RECEIPT);
        let original = fs::read(&receipt).unwrap();
        fs::remove_file(scripts.join("CoreBots.cs")).unwrap();
        let runner = fixture.runner();
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        assert_eq!(fixture.requests().len(), 3);
        press(cx, "tab tab enter");
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fs::read(receipt).unwrap(), original);
        assert!(!scripts.join("CoreBots.cs").exists());
        assert_eq!(fixture.requests().len(), 5);
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.setup.is_none()));
    }

    #[gpui::test]
    fn retry_after_a_script_failure_reuses_verified_support(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        let (dialogs, cx) = open(&fixture, cx);
        press(cx, "tab tab enter");
        assert!(runner.ready().unwrap().is_some());
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        assert!(!scripts.exists());
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.setup.is_some()));
        fixture.scripts();
        press(cx, "enter");
        assert!(scripts.join("Example.cs").exists());
        assert_eq!(fixture.requests().len(), 6);
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.setup.is_none()));
    }

    #[gpui::test]
    fn escape_cancels_only_this_request_and_retry_keeps_its_target(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        start_collection(&dialogs, cx);
        let support = cx.update(|_, cx| {
            packages::packages(cx).update(cx, |p, cx| p.install_skua(SkuaInstall::Support, cx))
        });
        escape_before_delivery(cx);
        cx.run_until_parked();
        drop(support);
        assert!(
            cx.update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
                .contains("Skua script installation cancelled.")
        );
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        assert!(runner.ready().unwrap().is_some());
        assert!(!scripts.exists());
        assert_eq!(fixture.requests().len(), 2);
        press(cx, "enter");
        assert!(scripts.join("Example.cs").exists());
        assert_eq!(fixture.requests().len(), 5);
    }

    fn start_collection(dialogs: &Entity<PackageDialogs>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            dialogs.update(cx, |dialogs, cx| {
                dialogs.start_skua(SkuaInstall::Collection, cx)
            });
            window.draw(cx).clear(cx);
        });
    }

    fn escape_before_delivery(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
        });
    }

    #[gpui::test]
    fn early_escape_stops_downloads_and_retry_installs(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        start_collection(&dialogs, cx);
        escape_before_delivery(cx);
        cx.run_until_parked();
        assert!(fixture.requests().is_empty());
        assert!(runner.ready().unwrap().is_none());
        assert!(
            cx.update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
                .contains("cancelled")
        );
        press(cx, "enter");
        assert_eq!(fixture.requests().len(), 5);
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        assert!(scripts.join("Example.cs").is_file());
    }

    #[gpui::test]
    fn escape_keeps_another_collection_request_alive(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        start_collection(&dialogs, cx);
        let other = cx.update(|_, cx| {
            packages::packages(cx).update(cx, |p, cx| p.install_link("auqw/Scripts", "", cx))
        });
        escape_before_delivery(cx);
        cx.run_until_parked();
        let installed = futures::FutureExt::now_or_never(other).unwrap().unwrap();
        assert!(installed.root.join("Example.cs").is_file());
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fixture.requests().len(), 5);
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.setup.is_none()));
    }

    #[gpui::test]
    fn reopening_during_setup_reports_one_install_without_selecting_it(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        let (dialogs, window) = open(&fixture, cx);
        let scripts = window.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        start_collection(&dialogs, window);
        window.update(|window, _| window.remove_window());
        drop(dialogs);
        let (reopened, mut window) = open_host(cx);
        let mut events = cx.events::<PackageEvent, _>(&reopened);
        cx.run_until_parked();
        assert!(runner.ready().unwrap().is_some());
        assert!(scripts.join(packages::RECEIPT).is_file());
        assert_eq!(fixture.requests().len(), 5);
        assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
        assert!(events.try_recv().is_err());
        assert!(window.debug_bounds("toast: Installed Skua").is_some());
        assert!(cx.read(|cx| packages::packages(cx).read(cx).activity().is_none()));
    }

    #[gpui::test]
    fn closing_after_publication_reports_success_on_next_open_only(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        fixture.runner();
        fixture.scripts();
        let (dialogs, window) = open(&fixture, cx);
        let scripts = window.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        start_collection(&dialogs, window);
        while !scripts.join("Example.cs").is_file() {
            assert!(window.executor().tick());
        }
        window.update(|window, _| window.remove_window());
        drop(dialogs);
        cx.run_until_parked();
        assert!(cx.read(|cx| packages::packages(cx).read(cx).activity().is_none()));
        let (reopened, mut window) = open_host(cx);
        let mut events = cx.events::<PackageEvent, _>(&reopened);
        cx.run_until_parked();
        assert!(window.debug_bounds("toast: Installed Skua").is_some());
        assert!(events.try_recv().is_err());
        window.update(|window, _| window.remove_window());
        drop(reopened);
        let (_, mut window) = open_host(cx);
        cx.run_until_parked();
        assert!(window.debug_bounds("toast: Installed Skua").is_none());
    }

    #[gpui::test]
    fn closing_before_support_setup_keeps_only_support_requested(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        let (dialogs, window) = open(&fixture, cx);
        dialogs.update(window, |dialogs, cx| {
            dialogs.start_skua(SkuaInstall::Support, cx)
        });
        window.update(|window, _| window.remove_window());
        drop(dialogs);
        cx.run_until_parked();
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fixture.requests().len(), 2);
        let (_, mut window) = open_host(cx);
        cx.run_until_parked();
        assert!(window.debug_bounds("toast: Installed C# support").is_some());
    }

    #[gpui::test]
    fn background_setup_reports_script_errors_on_reopen(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        let (dialogs, window) = open(&fixture, cx);
        start_collection(&dialogs, window);
        window.update(|window, _| window.remove_window());
        drop(dialogs);
        cx.run_until_parked();
        assert!(runner.ready().unwrap().is_some());
        let (_, mut window) = open_host(cx);
        cx.run_until_parked();
        assert!(
            window
                .debug_bounds("toast: Couldn’t install Skua scripts")
                .is_some()
        );
    }

    fn late_escape(cx: &mut TestAppContext, ready: bool, reopen: bool) {
        let fixture = SkuaFixture::new();
        let runner = fixture.runner();
        fixture.scripts();
        fixture.init(cx);
        cx.update(mira_ui::init);
        let (dialogs, mut window) = open_host(cx);
        let cx = &mut window;
        cx.run_until_parked();
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        cx.simulate_accessibility_activation();
        if ready {
            press(cx, "tab tab tab enter");
            assert_eq!(fixture.requests().len(), 2);
            cx.update(|window, cx| {
                dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx))
            });
            cx.run_until_parked();
        }
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        let mut events = cx.events::<PackageEvent, _>(&dialogs);
        start_collection(&dialogs, cx);
        while !scripts.join("Example.cs").is_file() {
            assert!(cx.executor().tick());
        }
        escape_before_delivery(cx);
        if reopen {
            escape_before_delivery(cx);
            cx.update(|window, cx| {
                dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx))
            });
        }
        cx.run_until_parked();
        assert!(scripts.join(packages::RECEIPT).is_file());
        assert!(cx.debug_bounds("toast: Installed Skua").is_some());
        if reopen {
            assert_eq!(focused_control(cx)["label"], "GitHub link");
        } else {
            let tree = cx
                .update(|window, _| window.debug_a11y_tree_json())
                .unwrap();
            let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
            let notices = tree["nodes"]
                .as_object()
                .unwrap()
                .values()
                .filter(|node| node["aria"]["label"] == "Installed Skua");
            assert_eq!(notices.count(), 1);
        }
        assert!(runner.ready().unwrap().is_some());
        assert_eq!(fixture.requests().len(), 5);
        assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
        assert!(events.try_recv().is_err());
        dialogs.read_with(cx, |dialogs, _| {
            assert!(dialogs.setup.is_none());
            assert_eq!(dialogs.install.is_some(), reopen);
        });
    }

    #[gpui::test]
    fn escape_after_publication_refreshes_library(cx: &mut TestAppContext) {
        late_escape(cx, false, false);
    }

    #[gpui::test]
    fn escape_after_publication_with_ready_support_refreshes_library(cx: &mut TestAppContext) {
        late_escape(cx, true, false);
    }

    #[gpui::test]
    fn dismissed_publication_leaves_the_next_dialog_open(cx: &mut TestAppContext) {
        late_escape(cx, true, true);
    }

    fn focused_control(cx: &mut VisualTestContext) -> serde_json::Value {
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        tree["nodes"][tree["gpui_focus"].as_str().unwrap()]["aria"].clone()
    }

    #[gpui::test]
    fn a_broken_app_manifest_explains_the_failure_without_offering_repair(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        press(cx, "tab tab enter");
        let before = fixture.requests();
        fixture.break_manifest();
        cx.simulate_accessibility_activation();
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        assert!(tree.contains("support manifest"));
        assert!(!tree.contains("Repair C# support"));
        cx.simulate_input("github.com/auqw/Scripts");
        press(cx, "enter");
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.install.is_some()));
        assert_eq!(fixture.requests(), before);
    }

    #[gpui::test]
    fn setup_cannot_retry_a_manifest_that_broke_after_opening(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        fixture.runner();
        let (dialogs, cx) = open(&fixture, cx);
        cx.simulate_accessibility_activation();
        fixture.break_manifest();
        start_collection(&dialogs, cx);
        cx.run_until_parked();
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        assert!(tree.contains("support manifest"));
        assert!(!tree.contains("Retry"));
        assert_eq!(focused_control(cx)["label"], "Close");
        press(cx, "enter");
        assert!(dialogs.read_with(cx, |dialogs, _| dialogs.setup.is_none()));
        assert!(fixture.requests().is_empty());
    }

    #[gpui::test]
    fn install_controls_describe_the_download_and_permissions(cx: &mut TestAppContext) {
        let fixture = SkuaFixture::new();
        fixture.runner();
        let (dialogs, cx) = open(&fixture, cx);
        cx.simulate_resize(gpui::size(px(800.0), px(400.0)));
        cx.simulate_accessibility_activation();
        cx.update(|_, cx| {
            packages::packages(cx).update(cx, |state, cx| {
                state.mark_support(SupportStatus::Missing(74_600_000), None);
                cx.notify();
            })
        });
        cx.run_until_parked();
        let check = |cx: &mut VisualTestContext, label: &str, collection: bool| {
            let control = focused_control(cx);
            assert_eq!(control["label"], label);
            let detail = control["description"].as_str().unwrap();
            assert!(detail.contains("C# support by Mira") && detail.contains("74.6 MB download"));
            assert!(detail.contains("C# scripts run with your account’s permissions."));
            assert_eq!(detail.contains("auqw"), collection);
        };
        press(cx, "tab tab");
        check(cx, "Install Skua", true);
        press(cx, "tab");
        check(cx, "Install C# support", false);
        press(cx, "shift-tab shift-tab shift-tab");
        cx.simulate_input("github.com/auqw/Scripts");
        cx.run_until_parked();
        check(cx, "GitHub link", true);
        press(cx, "tab");
        check(cx, "Branch", true);
        press(cx, "tab tab tab");
        check(cx, "Install Skua", true);
        press(cx, "shift-tab shift-tab shift-tab");
        cx.simulate_input("main");
        cx.run_until_parked();
        assert!(focused_control(cx)["description"].is_null());
        press(cx, "shift-tab");
        assert!(focused_control(cx)["description"].is_null());
        press(cx, "escape");
        dialogs.update(cx, |dialogs, cx| dialogs.open_support(cx));
        cx.run_until_parked();
        check(cx, "Finish Skua setup", false);
        assert!(fixture.requests().is_empty());
    }

    #[test]
    fn snapshot_skua_setup() {
        dialogs("skua-after", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            packages::packages(cx).update(cx, |state, _| {
                state.mark_support(SupportStatus::Missing(74_600_000), None)
            });
        });
        dialogs("skua-link", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            let install = dialogs.install.as_mut().unwrap();
            install.link.update(cx, |input, cx| {
                input.set_text("https://github.com/auqw/Scripts/tree/Skua", cx)
            });
            packages::packages(cx).update(cx, |state, _| {
                state.mark_support(SupportStatus::Missing(74_600_000), None)
            });
        });
        dialogs("skua-finish", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            let install = dialogs.install.as_mut().unwrap();
            install.loading = None;
            install.recommended.scripts_installed = true;
            packages::packages(cx).update(cx, |state, _| {
                state.mark_support(SupportStatus::Missing(74_600_000), None)
            });
        });
        dialogs("skua-unavailable", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            let install = dialogs.install.as_mut().unwrap();
            install.loading = None;
            install.recommended.scripts_installed = true;
            packages::packages(cx).update(cx, |state, _| {
                state.mark_support(SupportStatus::Unavailable(
                    "Mira’s C# support manifest is damaged (missing field `protocol` at line 1 column 314). Reinstall Mira.".into(),
                ), None)
            });
        });
        dialogs("skua-repair", |dialogs, _, cx| {
            packages::packages(cx).update(cx, |state, _| {
                state.mark_support(SupportStatus::Damaged(74_600_000), None)
            });
            dialogs.open_support(cx);
        });
        dialogs("skua-progress", |dialogs, _, _| {
            dialogs.setup = Some(Setup {
                target: SkuaInstall::Collection,
                phase: Phase::Running {
                    transfer: Transfer {
                        scripts: true,
                        support_bytes: 74_600_000,
                        received: 4_100_000,
                        total: Some(8_900_000),
                        verifying: false,
                    },
                    cancelled: false,
                    _work: Task::ready(()),
                },
                focus_action: true,
            });
        });
        dialogs("skua-retry", |dialogs, _, _| {
            dialogs.retry_skua(
                SkuaInstall::Collection,
                "Couldn’t install Skua scripts",
                Some("The connection to GitHub was interrupted.".into()),
            );
        });
    }
}
