use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, StyledExt as _, Tone, h_flex,
    primitives::{Alert, Button, Field, Input, InputEvent, button::Variant},
    v_flex,
};

use super::{Code, Preview, Session, previews, running};
use crate::{
    ruffle_view::{CloseSession, bar_title, drag_area, window_bar},
    single_window::{self, Spec},
    updates::{block_on, github, message, release},
};

const WIDTH: f32 = 452.;
const HEIGHT: f32 = 264.;

enum Stage {
    Enter(Option<SharedString>),
    Checking {
        _task: Task<()>,
    },
    Review {
        code: Code,
        title: String,
        zip: release::Download,
    },
    Downloading {
        code: Code,
        percent: u8,
        _task: Task<()>,
    },
    Feedback(Preview),
}

struct TryFix {
    focus: FocusHandle,
    input: Entity<Input>,
    stage: Stage,
}

pub(super) fn open(link: Option<Code>, cx: &mut App) {
    single_window::open(
        Spec {
            name: "the preview window",
            title: "Try a fix",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(WIDTH), px(HEIGHT)),
            root: |view: &TryFix| &view.focus,
        },
        move |view, window, cx| {
            if matches!(view.stage, Stage::Downloading { .. }) {
                return;
            }
            if let Some(link) = link {
                view.lookup(link, cx);
            } else if running().is_none() && matches!(view.stage, Stage::Feedback(_)) {
                view.stage = Stage::Enter(None);
                view.input.update(cx, |input, cx| input.set_text("", cx));
                window.focus(&view.input.focus_handle(cx), cx);
                cx.notify();
            }
        },
        move |window, cx| {
            crate::settings::follow_system(window);
            cx.new(|cx| {
                let mut view = TryFix::new(cx);
                if let Some(link) = link {
                    view.lookup(link, cx);
                } else if running().is_none() {
                    window.focus(&view.input.focus_handle(cx), cx);
                }
                view
            })
        },
        cx,
    )
    .detach();
}

impl TryFix {
    fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| Input::new("Preview code", cx).placeholder("123-1"));
        cx.subscribe(&input, |this, _, event, cx| {
            if let Stage::Enter(error) = &mut this.stage {
                match event {
                    InputEvent::Submitted => this.submit(cx),
                    InputEvent::Changed => {
                        *error = None;
                        cx.notify();
                    }
                }
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            input,
            stage: running().map_or(Stage::Enter(None), Stage::Feedback),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(code) = Code::parse(self.input.read(cx).text().trim()) {
            self.lookup(code, cx);
        } else {
            self.stage = Stage::Enter(Some("Enter a code like 123-1.".into()));
            cx.notify();
        }
    }

    fn lookup(&mut self, code: Code, cx: &mut Context<Self>) {
        cx.notify();
        let client = github(cx);
        let task = cx.background_spawn(async move { block_on(release::preview(&client?, code)) });
        self.stage = Stage::Checking {
            _task: cx.spawn(async move |this, cx| {
                let found = task.await;
                let _ = this.update(cx, |view, cx| {
                    view.stage = match found {
                        Ok((title, zip)) => Stage::Review { code, title, zip },
                        Err(error) => Stage::Enter(Some(message(&error))),
                    };
                    cx.notify();
                });
            }),
        };
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Stage::Review { code, zip, .. } = &self.stage else {
            return;
        };
        let (code, zip, client) = (*code, zip.clone(), github(cx));
        let (report, progress) = async_channel::unbounded();
        let work = cx.background_spawn(async move {
            let mut last = 0;
            let session = Session::new(&previews()?)?;
            let client = client?;
            let (session, preview) = block_on(async {
                let download = session.download(&client, code, &zip, |fraction| {
                    let percent = (fraction * 100.) as u8;
                    if percent != last {
                        let _ = report.try_send(percent);
                        last = percent;
                    }
                });
                tokio::select! {
                    _ = report.closed() => anyhow::bail!("Preview canceled"),
                    result = download => result,
                }
            })?;
            anyhow::ensure!(!report.is_closed(), "Preview canceled");
            session.copy_profile(&crate::data_dir()?, &crate::files_dir()?)?;
            anyhow::ensure!(!report.is_closed(), "Preview canceled");
            session.launch()?;
            anyhow::Ok(preview)
        });
        self.stage = Stage::Downloading {
            code,
            percent: 0,
            _task: cx.spawn(async move |this, cx| {
                while let Ok(next) = progress.recv().await {
                    let _ = this.update(cx, |view, cx| {
                        if let Stage::Downloading { percent, .. } = &mut view.stage {
                            *percent = next;
                            cx.notify();
                        }
                    });
                }
                let ready = work.await;
                let _ = this.update(cx, |view, cx| {
                    view.stage = match ready {
                        Ok(preview) => Stage::Feedback(preview),
                        Err(error) => Stage::Enter(Some(message(&error))),
                    };
                    cx.notify();
                });
            }),
        };
        cx.notify();
    }
}

impl Render for TryFix {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut body = v_flex().gap(theme.space(3.)).flex_1();
        let mut actions = h_flex().gap(theme.space(2.)).justify_end().flex_wrap();
        let title = match self.stage {
            Stage::Feedback(build) => format!("Mira Preview {}", build.code),
            _ => "Try a fix".to_owned(),
        };
        let heading = |text: String| div().text_heading(theme.typography).child(text);
        let note = |text: SharedString| div().text_color(theme.muted_foreground).child(text);
        let cancel =
            Button::new("cancel", "Cancel").on_click(|_, window, _| window.remove_window());
        match &self.stage {
            Stage::Enter(error) => {
                body = body
                    .child(Field::new("Preview code", self.input.clone()))
                    .when_some(error.clone(), |body, error| {
                        body.child(
                            Alert::new("preview-error", Tone::Danger, "Couldn’t open preview")
                                .body(error),
                        )
                    })
                    .when(error.is_none(), |body| {
                        body.child(note(
                            "Use the code from the maintainer’s GitHub reply.".into(),
                        ))
                    });
                actions = actions.child(cancel).child(
                    Button::new("lookup", "Find preview")
                        .variant(Variant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                );
            }
            Stage::Checking { .. } => {
                body = body.child("Looking up preview…");
                actions = actions.child(cancel);
            }
            Stage::Review { code, title, zip } => {
                body = body
                    .child(heading(format!("Preview {code} · {:.1} MB", zip.size as f64 / 1_000_000.)))
                    .child(div().child(title.clone()))
                    .child(note("Mira Preview runs separately with a copy of your settings and Mira scripts. External folders stay shared. Sign in again if needed. Quit the preview to remove it.".into()));
                actions = actions.child(cancel).child(
                    Button::new("download", "Download and open")
                        .variant(Variant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
                );
            }
            Stage::Downloading { code, percent, .. } => {
                body = body.child(if *percent == 100 {
                    format!("Preparing preview {code}…")
                } else {
                    format!("Downloading preview {code}… {percent}%")
                });
                actions = actions.child(cancel);
            }
            Stage::Feedback(preview) => {
                let Preview { code, issue } = *preview;
                body = body.child(heading("Did the fix work?".into()))
                    .child(note("Try the same steps in Mira Preview. Choose a result to copy a reply and open the issue on GitHub.".into()))
                    .child(div().text_caption(theme.typography).text_color(theme.muted_foreground)
                        .child(format!("Paste and edit your reply on #{issue}. No files or logs are attached.")));
                for (id, label, reply) in [
                    ("fixed", "Fixed", "This fixed the issue."),
                    ("broken", "Still broken", "I still have the same issue."),
                    ("other", "Something else", "I got a different result."),
                ] {
                    actions = actions.child(Button::new(id, label).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(format!(
                            "Preview {code} · {reply}"
                        )));
                        cx.open_url(&format!("{}/issues/{issue}", env!("CARGO_PKG_REPOSITORY")));
                    }));
                }
            }
        }
        v_flex()
            .size_full()
            .window_surface(&theme)
            .track_focus(&self.focus)
            .key_context(FOCUS_SCOPE)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .child(mira_ui::nav::pointer_probe())
            .child(crate::quit::Overlay)
            .child(
                window_bar(window, cx)
                    .child(bar_title(title, cx))
                    .child(drag_area().flex_1()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(theme.space(3.))
                    .p(theme.space(4.))
                    .child(
                        div()
                            .id("preview-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .child(actions),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::release::Update;

    #[test]
    fn snapshot_try_a_fix() {
        for mode in ["enter", "review", "feedback", "error"] {
            let name = format!("try-a-fix-{mode}");
            for file in mira_ui::snapshot(&name, size(px(WIDTH), px(HEIGHT)), |_, cx| {
                cx.new(|cx| {
                    let mut view = TryFix::new(cx);
                    let version = semver::Version::parse("0.5.4-preview.422.1.421").unwrap();
                    let preview = Preview::parse(&version).unwrap();
                    view.stage = match mode {
                        "review" => Stage::Review {
                            code: preview.code,
                            title: "Run Skua scripts that use older CoreBots version checks".into(),
                            zip: Update::preview(version).zip,
                        },
                        "feedback" => Stage::Feedback(preview),
                        "error" => Stage::Enter(Some(
                            "No preview for 422-1. Check the code or ask for a new build.".into(),
                        )),
                        _ => Stage::Enter(None),
                    };
                    view
                })
            }) {
                println!("{}", file.display());
            }
        }
    }
}
