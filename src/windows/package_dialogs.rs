#[cfg(test)]
mod skua;

use std::{collections::VecDeque, path::PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Tone, h_flex,
    primitives::{
        Alert, Button, Dialog, Field, Input, InputEvent, Toast, ToastId, Toaster,
        button::{Size, Variant},
    },
    v_flex,
};

use super::form::note;
use crate::packages::{
    self, Activity, Collection, Edits, Failure, Installed, Locator, PackageUpdated,
    PackagesChanged, Recommended,
};

const WIDTH: f32 = 440.0;
const LISTED_EDITS: usize = 8;

#[derive(Clone)]
pub(super) enum PackageEvent {
    Installed(PathBuf),
    Changed,
}

struct Install {
    link: Entity<Input>,
    link_error: Option<SharedString>,
    error: Option<SharedString>,
    recommended: Vec<Recommended>,
    loading: Option<Task<()>>,
    linked: Option<&'static str>,
    _changes: Subscription,
}

impl Install {
    fn locator(&self, cx: &App) -> Result<Locator, String> {
        Locator::parse(self.link.read(cx).text())
    }
}

struct Confirm {
    root: PathBuf,
    name: SharedString,
    edits: Edits,
}

struct Uninstall {
    root: PathBuf,
    name: SharedString,
    error: Option<SharedString>,
}

#[derive(Clone)]
pub(super) struct Pending {
    pub(super) root: PathBuf,
    pub(super) name: SharedString,
    pub(super) from: SharedString,
    pub(super) to: SharedString,
}

struct Draft {
    link: SharedString,
    error: SharedString,
}

struct Installing {
    toast: ToastId,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

pub(super) struct PackageDialogs {
    install: Option<Install>,
    installing: Option<Installing>,
    confirmations: VecDeque<Confirm>,
    uninstall: Option<Uninstall>,
    review: Option<Vec<Pending>>,
    toasts: Entity<Toaster>,
    _packages: [Subscription; 2],
}

impl EventEmitter<PackageEvent> for PackageDialogs {}

impl PackageDialogs {
    pub(super) fn new(toasts: Entity<Toaster>, cx: &mut Context<Self>) -> Self {
        Self::report_install(&toasts, cx);
        Self {
            install: None,
            installing: None,
            confirmations: VecDeque::new(),
            uninstall: None,
            review: None,
            toasts,
            _packages: [
                cx.observe(&packages::packages(cx), |this, _, cx| {
                    Self::report_install(&this.toasts, cx);
                    cx.notify();
                }),
                cx.subscribe(
                    &packages::packages(cx),
                    |this, _, _: &PackagesChanged, cx| {
                        // The initiating window refreshes when it receives the install result.
                        if this.installing.is_none() {
                            cx.emit(PackageEvent::Changed);
                        }
                    },
                ),
            ],
        }
    }

    fn report_install(toasts: &Entity<Toaster>, cx: &mut App) {
        let result = packages::packages(cx).update(cx, |state, _| state.install_notice.take());
        if let Some(result) = result {
            Toaster::push(toasts, install_toast(result), cx);
        }
    }

    pub(super) fn open_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_install(None, window, cx);
    }

    fn show_install(&mut self, draft: Option<Draft>, window: &mut Window, cx: &mut Context<Self>) {
        let link = cx.new(|cx| {
            let mut input = Input::new("GitHub link", cx).placeholder("github.com/owner/repo");
            if let Some(draft) = &draft {
                input.set_text(draft.link.clone(), cx);
            }
            input
        });
        let changes = cx.subscribe_in(&link, window, Self::input_changed);
        let recommendations = packages::packages(cx).read(cx).recommended(cx);
        let loading = cx.spawn(async move |this, cx| {
            let recommended = recommendations.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(install) = &mut this.install {
                    install.recommended = recommended;
                    install.loading = None;
                    cx.notify();
                }
            });
        });
        self.install = Some(Install {
            link,
            link_error: None,
            error: draft.map(|draft| draft.error),
            recommended: Vec::new(),
            loading: Some(loading),
            linked: None,
            _changes: changes,
        });
        self.sync_collection(cx);
        cx.notify();
    }

    fn input_changed(
        &mut self,
        _: &Entity<Input>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Submitted) {
            return self.install_link(cx);
        }
        let Some(install) = &mut self.install else {
            return;
        };
        install.error = None;
        if install.link_error.take().is_some() {
            install
                .link
                .update(cx, |input, cx| input.set_invalid(false, cx));
        }
        cx.notify();
        self.sync_collection(cx);
    }

    fn sync_collection(&mut self, cx: &mut Context<Self>) {
        let Some(install) = &mut self.install else {
            return;
        };
        let linked = install
            .locator(cx)
            .ok()
            .and_then(|locator| Collection::at(&locator))
            .map(|collection| collection.description);
        if install.linked == linked {
            return;
        }
        install.linked = linked;
        install.link.update(cx, |input, cx| {
            input.set_description(linked.map(Into::into), cx)
        });
    }

    fn close_install(&mut self, cx: &mut Context<Self>) {
        self.install = None;
        cx.notify();
    }

    fn install_link(&mut self, cx: &mut Context<Self>) {
        let Some(install) = &mut self.install else {
            return;
        };
        let typed = SharedString::from(install.link.read(cx).text().to_owned());
        match install.locator(cx) {
            Ok(locator) => self.begin_install(locator, Some(typed), cx),
            Err(message) => {
                install.link_error = Some(message.into());
                install
                    .link
                    .update(cx, |input, cx| input.set_invalid(true, cx));
                cx.notify();
            }
        }
    }

    fn begin_install(
        &mut self,
        locator: Locator,
        typed: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let packages = packages::packages(cx);
        if self.installing.is_some() || packages.read(cx).activity().is_some() {
            match &mut self.install {
                Some(install) => install.error = Some(packages::BUSY.into()),
                None => {
                    Toaster::push(&self.toasts, Toast::new(packages::BUSY), cx);
                }
            }
            cx.notify();
            return;
        }
        let (cancel, task) = packages.update(cx, |state, cx| state.install(locator.clone(), cx));
        self.install = None;
        let this = cx.weak_entity();
        let toast = Toast::new("Installing package…")
            .loading()
            .action("Cancel", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.cancel_install(cx));
            });
        self.installing = Some(Installing {
            toast: Toaster::push(&self.toasts, toast, cx),
            cancel: Some(cancel),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let Some(dialogs) = this.upgrade() else {
                packages.update(cx, |state, cx| {
                    state.install_notice = Some(result);
                    cx.notify();
                });
                return;
            };
            dialogs.update(cx, |this, cx| {
                let Some(installing) = this.installing.take() else {
                    return;
                };
                cx.emit(match &result {
                    Ok(Installed { root, .. }) | Err(Failure::AlreadyInstalled { root, .. }) => {
                        PackageEvent::Installed(root.clone())
                    }
                    Err(_) => PackageEvent::Changed,
                });
                let error = match &result {
                    Err(Failure::Other(message)) => Some(SharedString::from(message.clone())),
                    _ => None,
                };
                let mut toast = install_toast(result);
                if let Some(error) = error {
                    let this = cx.weak_entity();
                    toast = toast.action("Try again", move |window, cx| {
                        let _ = this.update(cx, |this, cx| match &typed {
                            Some(link) => {
                                let draft = Draft {
                                    link: link.clone(),
                                    error: error.clone(),
                                };
                                this.show_install(Some(draft), window, cx);
                            }
                            None => this.begin_install(locator.clone(), None, cx),
                        });
                    });
                }
                Toaster::replace(&this.toasts, installing.toast, toast, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_install(&mut self, cx: &mut Context<Self>) {
        let Some(installing) = &mut self.installing else {
            return;
        };
        let Some(cancel) = installing.cancel.take() else {
            return;
        };
        let _ = cancel.send(());
        let toast = Toast::new("Cancelling install…").loading();
        installing.toast = Toaster::replace(&self.toasts, installing.toast, toast, cx);
    }

    pub(super) fn update(
        &mut self,
        root: PathBuf,
        name: SharedString,
        overwrite_edits: bool,
        cx: &mut Context<Self>,
    ) {
        let task = packages::packages(cx).update(cx, |packages, cx| {
            packages.update(root.clone(), overwrite_edits, cx)
        });
        cx.spawn(async move |this, cx| {
            if let Ok(PackageUpdated::Edited(edits)) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.confirmations.push_back(Confirm { root, name, edits });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn review_updates(&mut self, pending: Vec<Pending>, cx: &mut Context<Self>) {
        self.review = (!pending.is_empty()).then_some(pending);
        cx.notify();
    }

    fn update_all(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = self.review.take() {
            for pending in review {
                self.update(pending.root, pending.name, false, cx);
            }
        }
    }

    fn skip_edited(&mut self, cx: &mut Context<Self>) {
        self.confirmations.pop_front();
        cx.notify();
    }

    pub(super) fn open_uninstall(
        &mut self,
        root: PathBuf,
        name: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.uninstall = Some(Uninstall {
            root,
            name,
            error: None,
        });
        cx.notify();
    }

    fn close_uninstall(&mut self, cx: &mut Context<Self>) {
        self.uninstall = None;
        cx.notify();
    }

    fn confirm_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(uninstall) = &mut self.uninstall else {
            return;
        };
        uninstall.error = None;
        let root = uninstall.root.clone();
        let task = packages::packages(cx).update(cx, |packages, cx| packages.uninstall(root, cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.uninstall = None;
                    }
                    Err(message) => {
                        if let Some(uninstall) = &mut this.uninstall {
                            uninstall.error = Some(message.into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn install_toast(result: Result<Installed, Failure>) -> Toast {
    match result {
        Ok(installed) => Toast::new(format!("Installed {}", installed.name)).tone(Tone::Success),
        Err(Failure::AlreadyInstalled { name, .. }) => {
            Toast::new(format!("{name} is already installed"))
        }
        Err(Failure::Cancelled) => Toast::new("Install cancelled"),
        Err(Failure::Other(message)) => Toast::new("Couldn't install package")
            .body(message)
            .tone(Tone::Danger),
    }
}

fn edit_lines(edits: &Edits) -> Vec<String> {
    let tagged = |paths: &[crate::packages::PackagePath], tag: &str| {
        paths
            .iter()
            .map(|path| format!("{path}{tag}"))
            .collect::<Vec<_>>()
    };
    let mut lines = tagged(&edits.changed, "");
    lines.extend(tagged(&edits.added, " (added)"));
    lines.extend(tagged(&edits.removed, " (deleted)"));
    if lines.len() > LISTED_EDITS {
        let more = lines.len() - (LISTED_EDITS - 1);
        lines.truncate(LISTED_EDITS - 1);
        lines.push(format!("and {}", super::manager::plural(more, "more file")));
    }
    lines
}

impl Render for PackageDialogs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let typography = theme.typography;
        let state = packages::packages(cx).read(cx);
        let busy = self.installing.is_some() || state.activity().is_some();
        let linked = self.install.as_ref().and_then(|install| install.linked);
        let install = self.install.as_ref().map(|install| {
            let label = |text: &'static str| {
                div()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(text)
            };
            let recommended = if linked.is_some() {
                &[][..]
            } else {
                &install.recommended
            };
            v_flex()
                .gap(layout.space(4.0))
                .child(
                    Field::new("GitHub link", install.link.clone())
                        .error(install.link_error.clone()),
                )
                .when(busy && install.error.is_none(), |body| {
                    body.child(note(packages::BUSY, true, &theme))
                })
                .when_some(install.error.clone(), |body, error| {
                    body.child(
                        Alert::new("install-error", Tone::Danger, "Couldn't install package")
                            .body(error),
                    )
                })
                .when_some(linked, |body, description| {
                    body.child(note(description, true, &theme))
                })
                .when(!recommended.is_empty(), |body| {
                    body.child(
                        v_flex()
                            .gap(layout.space(1.5))
                            .pt(layout.space(1.0))
                            .child(label("Recommended"))
                            .children(recommended.iter().enumerate().map(
                                |(index, recommended)| {
                                    let chosen = recommended.locator.clone();
                                    let collection = Collection::at(&chosen);
                                    h_flex()
                                        .gap(layout.space(3.0))
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_title(typography)
                                                        .child(recommended.name.clone()),
                                                )
                                                .when_some(
                                                    recommended.description.clone(),
                                                    |column, description| {
                                                        column.child(note(
                                                            description,
                                                            true,
                                                            &theme,
                                                        ))
                                                    },
                                                ),
                                        )
                                        .child(
                                            Button::new(("install-recommended", index), "Install")
                                                .when_some(collection, |button, collection| {
                                                    button.description(collection.description)
                                                })
                                                .size(Size::Small)
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.begin_install(chosen.clone(), None, cx)
                                                })),
                                        )
                                },
                            )),
                    )
                })
        });
        let confirm = self.confirmations.front().map(|confirm| {
            v_flex()
                .gap(layout.space(0.5))
                .children(edit_lines(&confirm.edits).into_iter().map(|line| {
                    div()
                        .text_caption(typography)
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(line)
                }))
        });
        let confirm_title = self
            .confirmations
            .front()
            .map(|confirm| format!("Update {}?", confirm.name))
            .unwrap_or_default();
        let uninstall_title = self
            .uninstall
            .as_ref()
            .map(|uninstall| format!("Uninstall {}?", uninstall.name))
            .unwrap_or_default();
        let removing = self.uninstall.as_ref().is_some_and(|uninstall| {
            matches!(
                packages::packages(cx).read(cx).activity(),
                Some(Activity::Removing(root)) if *root == uninstall.root
            )
        });
        let uninstall_error = self
            .uninstall
            .as_ref()
            .and_then(|uninstall| uninstall.error.clone())
            .map(|error| {
                Alert::new(
                    "uninstall-error",
                    Tone::Danger,
                    "Couldn't uninstall package",
                )
                .body(error)
            });
        let review_description = match self.review.as_deref() {
            Some([_]) => {
                "This package will be updated to the latest version from GitHub. If you edited any files, Mira will ask before replacing them."
            }
            _ => {
                "These packages will be updated to their latest versions from GitHub. If you edited any files, Mira will ask before replacing them."
            }
        };
        let review_title = match self.review.as_deref() {
            Some([pending]) => format!("Update {}?", pending.name),
            Some(pending) => format!("Update {} packages?", pending.len()),
            None => String::new(),
        };
        let review = self.review.as_ref().map(|pending| {
            v_flex()
                .gap(layout.space(1.0))
                .children(pending.iter().map(|pending| {
                    h_flex()
                        .justify_between()
                        .gap(layout.space(3.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_title(typography)
                                .child(pending.name.clone()),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap(layout.space(1.0))
                                .font_family(theme.mono_family.clone())
                                .text_size(typography.mono)
                                .text_color(theme.muted_foreground)
                                .child(pending.from.clone())
                                .child("→")
                                .child(
                                    div().text_color(theme.foreground).child(pending.to.clone()),
                                ),
                        )
                }))
        });
        div()
            .child(
                Dialog::new("install-package", self.install.is_some(), "Install package")
                    .width(px(WIDTH))
                    .when_some(install, |dialog, body| dialog.body(body))
                    .action(
                        Button::new("cancel-install", "Cancel")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.close_install(cx))),
                    )
                    .action(
                        Button::new("confirm-install", "Install package")
                            .variant(Variant::Primary)
                            .when_some(linked, |button, description| button.description(description))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.install_link(cx))),
                    )
                    .on_close({
                        let this = cx.weak_entity();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.close_install(cx));
                        }
                    }),
            )
            .child(
                Dialog::new("confirm-update", !self.confirmations.is_empty(), confirm_title)
                    .alert()
                    .description(
                        "You changed these files since installing. Updating replaces them and moves your version to the Trash.",
                    )
                    .when_some(confirm, |dialog, body| dialog.body(body))
                    .action(
                        Button::new("keep-edits", "Cancel")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.skip_edited(cx))),
                    )
                    .action(
                        Button::new("overwrite-edits", "Update")
                            .variant(Variant::Primary)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(confirm) = this.confirmations.pop_front() {
                                    this.update(confirm.root, confirm.name, true, cx);
                                }
                            })),
                    )
                    .on_close({
                        let this = cx.weak_entity();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.skip_edited(cx));
                        }
                    }),
            )
            .child(
                Dialog::new("uninstall-package", self.uninstall.is_some(), uninstall_title)
                    .alert()
                    .description(
                        "Mira will remove this package from Scripts and move its files to the Trash.",
                    )
                    .when_some(uninstall_error, |dialog, error| dialog.body(error))
                    .action(
                        Button::new("cancel-uninstall", "Cancel")
                            .variant(Variant::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.close_uninstall(cx))),
                    )
                    .action(
                        Button::new(
                            "confirm-uninstall",
                            if removing { "Uninstalling…" } else { "Uninstall package" },
                        )
                        .variant(Variant::Danger)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_uninstall(cx))),
                    )
                    .on_close({
                        let this = cx.weak_entity();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.close_uninstall(cx));
                        }
                    }),
            )
            .child(
                Dialog::new("review-updates", self.review.is_some(), review_title)
                    .alert()
                    .description(review_description)
                    .when_some(review, |dialog, body| dialog.body(body))
                    .action(Button::new("cancel-updates", "Cancel").variant(Variant::Ghost).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.review = None;
                            cx.notify();
                        },
                    )))
                    .action(
                        Button::new("confirm-updates", "Update")
                            .variant(Variant::Primary)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.update_all(cx))),
                    )
                    .on_close({
                        let this = cx.weak_entity();
                        move |_, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.review = None;
                                cx.notify();
                            });
                        }
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io::Write as _, rc::Rc};

    use gpui::size;

    use super::*;
    use crate::{
        packages::{
            PackagePath,
            fake::{Fake, Reply},
        },
        test_support::scratch,
    };

    pub(super) fn dialogs(
        name: &str,
        prepare: impl Fn(&mut PackageDialogs, &mut Window, &mut Context<PackageDialogs>)
        + Copy
        + 'static,
    ) {
        mira_ui::snapshot(name, size(px(800.0), px(400.0)), move |window, cx| {
            let scratch = scratch(name);
            packages::init(
                scratch.join("packages"),
                scratch.join("skua"),
                scratch.join("token"),
                cx,
            );
            cx.new(|cx| {
                let mut dialogs = PackageDialogs::new(Toaster::new(window, cx), cx);
                prepare(&mut dialogs, window, cx);
                dialogs
            })
        });
    }

    #[test]
    fn snapshot_install_package() {
        dialogs("install-package", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            let install = dialogs.install.as_mut().unwrap();
            install.loading = None;
            install.recommended = vec![
                Recommended {
                    name: "Dailies".into(),
                    description: Some("Daily quests, spins and boss runs.".into()),
                    locator: Locator::parse("toommyliu/mira/tree/main/script-packages/dailies")
                        .unwrap(),
                },
                Recommended {
                    name: "Consumables".into(),
                    description: None,
                    locator: Locator::parse("toommyliu/mira/tree/main/script-packages/consumables")
                        .unwrap(),
                },
            ];
        });
    }

    #[test]
    fn snapshot_install_package_error() {
        dialogs("install-package-error", |dialogs, window, cx| {
            dialogs.open_install(window, cx);
            let install = dialogs.install.as_mut().unwrap();
            install.error = Some("This repository isn't a Mira package.".into());
        });
    }

    #[gpui::test]
    fn update_all_finishes_before_a_queued_check_even_after_the_window_closes(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let receipt = r#"{"repository":1,"owner":"o","repo":"r","path":"","branch":"main","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{}}"#;
        for dir in ["first", "second"] {
            let package = root.join("packages").join(dir);
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(package.join("package.json"), r#"{"name":"P","mira":{}}"#).unwrap();
            std::fs::write(package.join(crate::packages::RECEIPT), receipt).unwrap();
        }
        let fake = Fake::start();
        cx.update(mira_ui::init);
        let (dialogs, cx) = cx.add_window_view(|window, cx| {
            packages::init_against(fake.url(), root.join("packages"), root.join("skua"), cx);
            PackageDialogs::new(Toaster::new(window, cx), cx)
        });
        let pending = |dir: &str| Pending {
            root: root.join("packages").join(dir),
            name: dir.to_owned().into(),
            from: "1111111".into(),
            to: "3333333".into(),
        };
        let packages = cx.update(|_, cx| packages::packages(cx));
        let activity = Rc::new(RefCell::new(Vec::new()));
        let observed = activity.clone();
        let _subscription = cx.update(|_, cx| {
            cx.observe(&packages, move |packages, cx| {
                if let Some(action) = packages.read(cx).activity() {
                    observed.borrow_mut().push(action.clone());
                }
            })
        });
        dialogs.update(cx, |dialogs, cx| {
            dialogs.review_updates(vec![pending("first"), pending("second")], cx);
            dialogs.update_all(cx);
        });
        packages.update(cx, |packages, cx| packages.check_when_idle(true, cx));
        cx.update(|window, _| window.remove_window());
        drop(dialogs);
        cx.run_until_parked();
        packages.read_with(cx, |packages, _| {
            assert_eq!(packages.activity(), None);
            for dir in ["first", "second"] {
                let status = packages.status(&root.join("packages").join(dir));
                assert!(
                    matches!(
                        status,
                        Some(packages::PackageStatus::Failed(message)) if message.starts_with("Couldn't find o/r")
                    ),
                    "{dir}: {status:?}",
                );
            }
        });
        activity.borrow_mut().dedup();
        assert_eq!(
            activity.borrow().as_slice(),
            [
                Activity::Updating(pending("first").root),
                Activity::Updating(pending("second").root),
                Activity::Checking,
            ]
        );
        assert_eq!(fake.requests().len(), 4);
    }

    #[gpui::test]
    fn a_bad_link_is_reported_under_the_field_until_it_changes(cx: &mut gpui::TestAppContext) {
        let root = scratch("bad-link");
        let fake = Fake::start();
        cx.update(mira_ui::init);
        let (dialogs, cx) = cx.add_window_view(|window, cx| {
            packages::init_against(fake.url(), root.join("packages"), root.join("skua"), cx);
            PackageDialogs::new(Toaster::new(window, cx), cx)
        });
        let link_error = |dialogs: &PackageDialogs| {
            let install = dialogs.install.as_ref().unwrap();
            install.link_error.clone()
        };
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
        cx.run_until_parked();
        dialogs.update(cx, |dialogs, cx| dialogs.install_link(cx));
        dialogs.read_with(cx, |dialogs, _| {
            assert_eq!(
                link_error(dialogs).as_deref(),
                Some("Use a link like github.com/owner/repo.")
            );
        });
        let input = dialogs.read_with(cx, |dialogs, _| {
            dialogs.install.as_ref().unwrap().link.clone()
        });
        input.update(cx, |input, cx| input.set_text("github.com/o/r", cx));
        cx.run_until_parked();
        dialogs.read_with(cx, |dialogs, _| assert_eq!(link_error(dialogs), None));
        assert!(fake.requests().is_empty());
        std::fs::remove_dir_all(root).ok();
    }

    #[gpui::test]
    fn a_failed_uninstall_keeps_its_dialog_open_with_the_error(cx: &mut gpui::TestAppContext) {
        let root = scratch("uninstall");
        std::fs::create_dir_all(root.join("packages")).unwrap();
        let fake = Fake::start();
        cx.update(mira_ui::init);
        let (dialogs, cx) = cx.add_window_view(|window, cx| {
            packages::init_against(fake.url(), root.join("packages"), root.join("skua"), cx);
            PackageDialogs::new(Toaster::new(window, cx), cx)
        });
        dialogs.update(cx, |dialogs, cx| {
            dialogs.open_uninstall(root.join("packages/gone"), "Gone".into(), cx);
            dialogs.confirm_uninstall(cx);
        });
        cx.run_until_parked();
        dialogs.read_with(cx, |dialogs, _| {
            let uninstall = dialogs.uninstall.as_ref().expect("the dialog stays open");
            assert!(
                uninstall
                    .error
                    .as_ref()
                    .is_some_and(|error| error.starts_with("Couldn't move it to the Trash")),
                "{:?}",
                uninstall.error
            );
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    fn serve_dailies(fake: &Fake) {
        let commit = "1".repeat(40);
        let manifest = r#"{"name":"Dailies","mira":{}}"#;
        fake.route(
            "/repos/o/r",
            Reply::json(r#"{"id":1,"name":"r","owner":{"login":"o"},"default_branch":"main"}"#),
        );
        fake.route(
            "/repos/o/r/branches/main",
            Reply::json(format!(
                r#"{{"commit":{{"sha":"{commit}","commit":{{"tree":{{"sha":"{commit}"}}}}}}}}"#
            )),
        );
        fake.route(
            &format!("/repos/o/r/contents/package.json?ref={commit}"),
            Reply::bytes(manifest.into()),
        );
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in [
            ("o-r-1111111/package.json", manifest),
            ("o-r-1111111/scripts/spin.ts", ""),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        fake.route(
            &format!("/repos/o/r/zipball/{commit}"),
            Reply::bytes(zip.finish().unwrap().into_inner()),
        );
    }

    fn start_install(
        dialogs: &mut PackageDialogs,
        link: &str,
        window: &mut Window,
        cx: &mut Context<PackageDialogs>,
    ) {
        dialogs.open_install(window, cx);
        let input = dialogs.install.as_ref().unwrap().link.clone();
        input.update(cx, |input, cx| input.set_text(link.to_owned(), cx));
        dialogs.install_link(cx);
    }

    struct Host {
        dialogs: Entity<PackageDialogs>,
        toasts: Entity<Toaster>,
    }

    pub(super) fn open_host(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<PackageDialogs>, gpui::VisualTestContext) {
        let window = cx.add_window(|window, cx| {
            let toasts = Toaster::new(window, cx);
            Host {
                dialogs: cx.new(|cx| PackageDialogs::new(toasts.clone(), cx)),
                toasts,
            }
        });
        let dialogs = window
            .root(cx)
            .unwrap()
            .read_with(cx, |host, _| host.dialogs.clone());
        (
            dialogs,
            gpui::VisualTestContext::from_window(window.into(), cx),
        )
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.dialogs.clone())
                .child(Toaster::layer(&self.toasts, window, cx))
        }
    }

    #[gpui::test]
    fn installing_closes_the_dialog_and_reports_in_a_toast(cx: &mut gpui::TestAppContext) {
        let root = scratch("install");
        let fake = Fake::start();
        serve_dailies(&fake);
        cx.update(mira_ui::init);
        cx.update(|cx| {
            packages::init_against(fake.url(), root.join("packages"), root.join("skua"), cx)
        });
        let (dialogs, ref mut cx) = open_host(cx);
        cx.run_until_parked();
        let events = Rc::new(RefCell::new(Vec::new()));
        let _events = cx.update(|_, cx| {
            let events = events.clone();
            cx.subscribe(&dialogs, move |_, event: &PackageEvent, _| {
                events.borrow_mut().push(match event {
                    PackageEvent::Installed(root) => format!("show {}", root.display()),
                    PackageEvent::Changed => "rescan".to_owned(),
                });
            })
        });
        let loading = "toast: Installing package…";
        let install = |link: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                dialogs.update(cx, |dialogs, cx| start_install(dialogs, link, window, cx));
                window.draw(cx).clear(cx);
            });
            assert!(dialogs.read_with(cx, |dialogs, _| dialogs.install.is_none()));
            assert!(cx.debug_bounds(loading).is_some(), "{link}");
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            assert!(cx.debug_bounds(loading).is_none(), "{link}");
        };

        install("github.com/o/missing", cx);
        assert!(cx.debug_bounds("toast: Couldn't install package").is_some());
        assert_eq!(*events.borrow(), ["rescan"]);

        install("github.com/o/r", cx);
        assert!(cx.debug_bounds("toast: Installed Dailies").is_some());
        assert!(root.join("packages/o-r/scripts/spin.ts").exists());
        assert_eq!(
            *events.borrow(),
            [
                "rescan".to_owned(),
                format!("show {}", root.join("packages/o-r").display())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snapshot_review_updates() {
        dialogs("review-package-updates", |dialogs, _, cx| {
            let pending = |dir: &str, name: &str, from: &str, to: &str| Pending {
                root: dir.into(),
                name: name.to_owned().into(),
                from: from.to_owned().into(),
                to: to.to_owned().into(),
            };
            dialogs.review_updates(
                vec![
                    pending("toommyliu-mira-dailies", "Dailies", "4e1c2f0", "9a8b7c6"),
                    pending("farming", "Farming", "1d2e3f4", "5a6b7c8"),
                ],
                cx,
            );
        });
    }

    #[test]
    fn snapshot_uninstall_package() {
        dialogs("uninstall-package", |dialogs, _, cx| {
            dialogs.open_uninstall("toommyliu-mira-dailies".into(), "Dailies".into(), cx);
        });
        dialogs("uninstall-package-error", |dialogs, _, cx| {
            dialogs.open_uninstall("toommyliu-mira-dailies".into(), "Dailies".into(), cx);
            if let Some(uninstall) = &mut dialogs.uninstall {
                uninstall.error =
                    Some("Couldn't move it to the Trash: Operation not permitted.".into());
            }
        });
    }

    #[test]
    fn snapshot_confirm_update() {
        dialogs("confirm-package-update", |dialogs, _, _| {
            let path = |text: &str| PackagePath::parse(text).unwrap();
            dialogs.confirmations.push_back(Confirm {
                root: "toommyliu-mira-dailies".into(),
                name: "Dailies".into(),
                edits: Edits {
                    changed: vec![path("scripts/spin.ts"), path("lib/wheel.ts")],
                    added: vec![path("scripts/my-farm.ts")],
                    removed: vec![path("scripts/old.ts")],
                },
            });
        });
    }
}
