mod import;

use std::time::Duration;

use gpui::{AnyView, Task};
use mira_ui::primitives::{Icon, icon};

use super::*;
use crate::storyboard::{Board, Story};

pub(crate) fn board() -> Board {
    Board {
        name: TITLE,
        size: window_size(),
        min_size: window_size(),
        stories: vec![
            Story {
                name: "Real v0.5.5 import",
                build: |window, cx| Scenario::Import.build(window, cx),
            },
            Story {
                name: "Interrupted v0.5.5 import",
                build: |window, cx| Scenario::Interrupted.build(window, cx),
            },
            Story {
                name: "Saved script inputs",
                build: |window, cx| Scenario::Inputs.build(window, cx),
            },
            Story {
                name: "Verification",
                build: |window, cx| Scenario::Verification.build(window, cx),
            },
            Story {
                name: "Storage unavailable",
                build: |window, cx| Scenario::Blocked.build(window, cx),
            },
            Story {
                name: "Original inputs available",
                build: |window, cx| Scenario::Fallback.build(window, cx),
            },
        ],
    }
}

#[derive(Clone, Copy)]
enum Scenario {
    Import,
    Interrupted,
    Inputs,
    Verification,
    Blocked,
    Fallback,
}

impl Scenario {
    fn build(self, window: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|cx| self.demo(window, cx)).into()
    }

    fn demo(self, window: &mut Window, cx: &mut Context<Demo>) -> Demo {
        let state = cx.new(|_| self.initial());
        let view = cx.new(|cx| MigrationWindow::new(state.clone(), cx));
        cx.subscribe_in(&state, window, |demo, _, choice, window, cx| {
            window.focus(&demo.view.read(cx).focus.clone(), cx);
            match choice {
                Choice::Retry => match demo.scenario {
                    Scenario::Import | Scenario::Interrupted => demo.play(Scenario::Import, cx),
                    _ => demo.play(Scenario::Inputs, cx),
                },
                Choice::Continue => demo.finish("Continuing with the original inputs", cx),
            }
        })
        .detach();
        window.focus(&view.read(cx).focus.clone(), cx);
        let mut demo = Demo {
            scenario: self,
            view,
            state,
            playback: None,
            result: None,
            fixture: None,
        };
        demo.animate(self, cx);
        demo
    }

    fn initial(self) -> State {
        match self {
            Self::Import | Self::Interrupted => State::Working {
                step: "Reading v0.5.5 script inputs".into(),
                counts: None,
            },
            Self::Inputs => inputs(START, TOTAL),
            Self::Verification => State::Working {
                step: "Verifying saved script inputs".into(),
                counts: None,
            },
            Self::Blocked => State::Failed {
                title: "Mira couldn’t read your saved script inputs".into(),
                message: "Allow Mira to read the file, then retry the update.".into(),
                details: "Permission denied (os error 13)\n~/Library/Application Support/Mira/script-inputs.json".into(),
                can_continue: false,
            },
            Self::Fallback => State::Failed {
                title: "Mira couldn’t save the updated inputs".into(),
                message: "Free up disk space and retry, or continue with the original inputs.".into(),
                details: "No space left on device (os error 28)\nSource: ~/Library/Application Support/Mira/script-inputs.json\nDestination: ~/Mira/inputs/community/dailies/a-very-long-script-name-for-weekly-reputation-quests.json".into(),
                can_continue: true,
            },
        }
    }
}

const START: usize = 8;
const TOTAL: usize = 24;

fn inputs(completed: usize, total: usize) -> State {
    State::Working {
        step: "Updating saved script inputs".into(),
        counts: Some(Counts { completed, total }),
    }
}

struct Demo {
    scenario: Scenario,
    view: Entity<MigrationWindow>,
    state: Entity<State>,
    playback: Option<Task<()>>,
    result: Option<SharedString>,
    fixture: Option<tempfile::TempDir>,
}

impl Demo {
    fn play(&mut self, scenario: Scenario, cx: &mut Context<Self>) {
        self.result = None;
        self.state.write(cx, scenario.initial());
        self.animate(scenario, cx);
        cx.notify();
    }

    fn animate(&mut self, scenario: Scenario, cx: &mut Context<Self>) {
        match scenario {
            Scenario::Import | Scenario::Interrupted => return self.import(scenario, cx),
            Scenario::Blocked | Scenario::Fallback => return,
            Scenario::Inputs | Scenario::Verification => {}
        }
        self.playback = Some(cx.spawn(async move |this, cx| {
            if matches!(scenario, Scenario::Inputs) {
                for completed in START + 1..=TOTAL {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    this.update(cx, |demo, cx| {
                        demo.state.write(cx, inputs(completed, TOTAL))
                    })
                    .ok();
                }
                this.update(cx, |demo, cx| {
                    demo.state.write(cx, Scenario::Verification.initial())
                })
                .ok();
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |demo, cx| {
                demo.finish("Saved script inputs verified", cx)
            })
            .ok();
        }));
    }

    fn finish(&mut self, result: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.result = Some(result.into());
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(result) = self.result.clone() else {
            return self.view.clone().into_any_element();
        };
        let theme = cx.theme();
        frame(window, cx)
            .child(
                v_flex()
                    .flex_1()
                    .p(theme.space(4.0))
                    .gap(theme.space(2.0))
                    .child(
                        h_flex()
                            .flex_1()
                            .gap(theme.space(2.0))
                            .child(icon(Icon::CircleCheck, theme.primary))
                            .child(
                                div()
                                    .id("migration-result")
                                    .track_focus(&self.view.read(cx).focus)
                                    .role(gpui::Role::Status)
                                    .aria_label(result.clone())
                                    .text_title(theme.typography)
                                    .child(result),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(theme.space(2.0))
                            .child(Button::new("replay", "Replay").on_click(cx.listener(
                                |demo, _, window, cx| {
                                    window.focus(&demo.view.read(cx).focus.clone(), cx);
                                    demo.fixture = None;
                                    demo.play(demo.scenario, cx)
                                },
                            )))
                            .when_some(self.fixture.as_ref(), |row, fixture| {
                                let folder = fixture.path().to_owned();
                                row.child(
                                    Button::new("show-files", "Show in Finder")
                                        .on_click(move |_, _, cx| cx.open_with_system(&folder)),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn press(cx: &mut VisualTestContext, keys: &'static str) {
        for key in keys.split(' ') {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            cx.run_until_parked();
        }
    }

    fn screen(cx: &mut VisualTestContext) -> String {
        cx.run_until_parked();
        cx.update(|window, _| window.debug_a11y_tree_json())
            .unwrap()
    }

    fn assert_result(cx: &mut VisualTestContext, expected: &str) {
        let tree: serde_json::Value = serde_json::from_str(&screen(cx)).unwrap();
        let focused = &tree["nodes"][tree["gpui_focus"].as_str().unwrap()];
        assert_eq!(focused["aria"]["label"], expected);
    }

    #[gpui::test]
    async fn reopening_shows_current_progress_and_only_safe_choices(cx: &mut TestAppContext) {
        cx.update(mira_ui::init);
        let state = cx.new(|_| Scenario::Blocked.initial());
        let mut choices = cx.events(&state);
        let first = cx.update(|cx| open(&state, cx)).await.unwrap();
        let mut window = VisualTestContext::from_window(first.into(), cx);
        window.simulate_accessibility_activation();
        let blocked = screen(&mut window);
        assert!(!blocked.contains("Continue"));
        assert!(blocked.contains("Permission denied (os error 13)"));
        press(&mut window, "enter");
        assert_eq!(choices.try_recv(), Ok(Choice::Retry));

        state.write(cx, inputs(17, TOTAL));
        assert!(screen(&mut window).contains("Updating saved script inputs, 17 of 24"));
        press(&mut window, "enter");
        assert!(choices.try_recv().is_err());
        window.dispatch_action(CloseSession);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        state.write(cx, inputs(19, TOTAL));
        let second = cx.update(|cx| open(&state, cx)).await.unwrap();
        let mut window = VisualTestContext::from_window(second.into(), cx);
        window.simulate_accessibility_activation();
        window.update(|window, _| window.activate_window());
        assert!(screen(&mut window).contains("19 of 24"));
        let replacement = cx.new(|_| Scenario::Fallback.initial());
        let mut choices = cx.events(&replacement);
        let reused = cx.update(|cx| open(&replacement, cx)).await.unwrap();
        assert_eq!(second.window_id(), reused.window_id());
        assert!(screen(&mut window).contains("Continue"));
        press(&mut window, "tab tab space");
        assert_eq!(choices.try_recv(), Ok(Choice::Continue));
        assert!(choices.try_recv().is_err());
        cx.update(close);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn interrupted_import_resumes_in_place_and_replay_starts_fresh(cx: &mut TestAppContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let (demo, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            Scenario::Interrupted.demo(window, cx)
        });
        cx.simulate_accessibility_activation();
        assert!(screen(cx).contains("0 of 2"));
        cx.executor().advance_clock(Duration::from_secs(3));
        let failure = screen(cx);
        assert!(failure.contains("Retry"));
        assert!(!failure.contains("Continue"));
        let folder = demo.read_with(cx, |demo, _| {
            demo.fixture.as_ref().unwrap().path().to_owned()
        });
        let inputs = folder.join("inputs");
        let legacy = folder.join("script-inputs.json");
        let original = std::fs::read(&legacy).unwrap();
        assert_eq!(std::fs::read_dir(&inputs).unwrap().count(), 1);

        press(cx, "enter");
        cx.executor().advance_clock(Duration::from_secs(3));
        assert_result(cx, "Verified on reopen · Hunt · Frogzard × 12");
        assert_eq!(std::fs::read_dir(&inputs).unwrap().count(), 2);
        assert_eq!(std::fs::read(&legacy).unwrap(), original);
        press(cx, "tab tab space");
        assert_eq!(cx.opened_path().as_ref(), Some(&folder));
        press(cx, "shift-tab space");
        assert!(!folder.exists());
        cx.executor().advance_clock(Duration::from_secs(3));
        assert!(screen(cx).contains("Retry"));
        let replay = demo.read_with(cx, |demo, _| {
            demo.fixture.as_ref().unwrap().path().to_owned()
        });
        assert!(replay.exists());
        drop(demo);
        cx.dispatch_action(CloseSession);
        cx.run_until_parked();
        assert!(!replay.exists());
    }

    #[test]
    fn snapshot_import_outcomes() {
        for (name, scenario) in [
            ("migration-import-verified", Scenario::Import),
            ("migration-import-interrupted", Scenario::Interrupted),
        ] {
            mira_ui::snapshot_with(
                name,
                window_size(),
                |window, cx| cx.new(|cx| scenario.demo(window, cx)),
                |cx, _| cx.advance_clock(Duration::from_secs(3)),
            );
        }
    }

    #[gpui::test]
    fn retry_verifies_inputs_and_replay_restores_the_failure(cx: &mut TestAppContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let (demo, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            Scenario::Fallback.demo(window, cx)
        });
        cx.simulate_resize(window_size());
        cx.simulate_accessibility_activation();
        assert!(screen(cx).contains("Continue"));
        let scroll = demo.read_with(cx, |demo, cx| demo.view.read(cx).scroll.clone());
        assert!(scroll.max_offset().y > px(0.0));
        let thumb = cx.debug_bounds("scrollbar-thumb").unwrap();
        assert!(thumb.top() >= scroll.bounds().top());
        assert!(thumb.bottom() <= scroll.bounds().bottom());
        press(cx, "pagedown");
        assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        press(cx, "home");
        assert_eq!(scroll.offset().y, px(0.0));
        press(cx, "enter");
        assert!(screen(cx).contains("8 of 24"));
        cx.executor().advance_clock(Duration::from_secs(3));
        assert!(screen(cx).contains("Verifying saved script inputs"));
        cx.executor().advance_clock(Duration::from_secs(2));
        assert_result(cx, "Saved script inputs verified");
        assert!(screen(cx).contains("Replay"));
        press(cx, "tab space");
        assert!(screen(cx).contains("Continue"));
        press(cx, "tab tab space");
        assert_result(cx, "Continuing with the original inputs");
        assert!(screen(cx).contains("Replay"));
    }
}
