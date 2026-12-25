use std::{cell::RefCell, rc::Rc};

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, point, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, Tone,
    primitives::{
        Button, Checkbox, CheckedState, Dot, DropdownMenu, Icon, List, ListItem, MenuItem, Popover,
        Select, SelectOption, Switch, Tab, Tabs,
        button::{Size, Variant},
    },
    snapshot,
};

// CI skips qualified `::snapshot_` names. Keep tests that check the rendered output here.
mod gallery;

type PaintScene = Box<dyn Fn(&mut Window, &mut Context<Scene>) -> gpui::AnyElement>;

struct Scene(PaintScene, gpui::FocusHandle);

impl Scene {
    fn open(
        render: impl Fn(&mut Window, &mut Context<Scene>) -> gpui::AnyElement + 'static,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> gpui::Entity<Scene> {
        let scene = cx.new(|cx| Scene(Box::new(render), cx.focus_handle()));
        let focus = scene.read(cx).1.clone();
        window.focus(&focus, cx);
        scene
    }
}

impl Render for Scene {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let typography = theme.typography;
        div()
            .size_full()
            .key_context(FOCUS_SCOPE)
            .track_focus(&self.1)
            .p(layout.space(4.0))
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(typography.body)
            .child((self.0)(window, cx))
    }
}

fn scene(
    name: &str,
    width: f32,
    height: f32,
    render: fn(&mut Window, &mut Context<Scene>) -> gpui::AnyElement,
) {
    snapshot(name, size(px(width), px(height)), move |window, cx| {
        Scene::open(render, window, cx)
    });
}

fn move_pointer(cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle, x: f32, y: f32) {
    use gpui::{MouseMoveEvent, PlatformInput, point};

    cx.update_window(owner, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(x), px(y)),
                ..Default::default()
            }),
            cx,
        );
        window.refresh();
    })
    .unwrap();
    cx.run_until_parked();
}

fn hover(cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle, x: f32, y: f32) {
    for nudge in [0.0, 1.0] {
        move_pointer(cx, owner, x + nudge, y);
        cx.capture_screenshot(owner).unwrap();
    }
}

#[test]
fn leaving_a_tooltip_during_its_entrance_fades_from_the_visible_frame() {
    use mira_ui::primitives::{Align, Placement, Side, Tooltip};
    use std::time::Duration;

    mira_ui::snapshot_with(
        "tooltip-interrupted",
        size(px(300.0), px(90.0)),
        |window, cx| {
            Scene::open(
                |_, _| {
                    div()
                        .w(px(100.0))
                        .child(
                            Tooltip::new("hint", "Script path", div().h(px(28.0)).child("Script"))
                                .placement(Placement::new(Side::Right, Align::Start)),
                        )
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            cx.update(|cx| cx.set_reduce_motion(false));
            cx.advance_clock(Duration::from_secs(1));
            let closed = cx.capture_screenshot(owner).unwrap();
            hover(cx, owner, 45.0, 30.0);
            cx.advance_clock(Duration::from_millis(48));
            cx.update_window(owner, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap();
            cx.run_until_parked();
            let entering = cx.capture_screenshot(owner).unwrap();
            assert!(
                entering != closed,
                "the tooltip must be visible before leaving"
            );
            move_pointer(cx, owner, 20.0, 75.0);
            let leaving = cx.capture_screenshot(owner).unwrap();
            assert!(
                leaving == entering,
                "the first exit frame must match the last entrance frame"
            );
            cx.advance_clock(mira_ui::motion::LEAVE);
            move_pointer(cx, owner, 21.0, 75.0);
            assert!(
                cx.capture_screenshot(owner).unwrap() == closed,
                "the fade must finish"
            );
            hover(cx, owner, 45.0, 30.0);
            assert!(
                cx.capture_screenshot(owner).unwrap() != entering,
                "a warm tooltip opens fully"
            );
        },
    );
}

fn assert_centered_checkbox_marks(
    cx: &mut gpui::HeadlessAppContext,
    owner: gpui::AnyWindowHandle,
    scale: u32,
) {
    cx.update_window(owner, |_, window, cx| {
        window.set_scale_factor(scale as f32);
        window.draw(cx).clear(cx);
    })
    .unwrap();
    let image = cx.capture_screenshot(owner).unwrap();
    let last = point(16 * scale - 1, 16 * scale - 1);
    for (name, top) in [("check", 22), ("minus", 50)] {
        let fill = image.get_pixel(18 * scale, (top + 8) * scale)[0];
        let mut first_ink = last;
        let mut last_ink = point(0, 0);
        for y in 2 * scale..14 * scale {
            for x in 2 * scale..14 * scale {
                let pixel = image.get_pixel(16 * scale + x, top * scale + y)[0];
                if pixel.abs_diff(fill) > 64 {
                    first_ink = first_ink.min(&point(x, y));
                    last_ink = last_ink.max(&point(x, y));
                }
            }
        }
        assert!(first_ink.x <= last_ink.x, "missing {name} at {scale}×");
        assert_eq!(first_ink, last - last_ink, "{name} margins at {scale}×");
    }
}

#[test]
fn checkbox_centers_its_marks_and_keeps_its_solid_rounded_edge_on_hover() {
    mira_ui::snapshot_with(
        "checkbox-hover",
        size(px(160.0), px(104.0)),
        |window, cx| {
            Scene::open(
                |_, _| {
                    div()
                        .child(
                            Checkbox::new("rewards", "Rewards", CheckedState::Checked)
                                .on_toggle(|_, _, _| {}),
                        )
                        .child(Checkbox::new("mixed", "Mixed", CheckedState::Indeterminate))
                        .child(Checkbox::new("off", "Unchecked", CheckedState::Unchecked))
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            hover(cx, owner, 24.0, 30.0);
            for scale in [1, 2] {
                assert_centered_checkbox_marks(cx, owner, scale);
            }
            let image = cx.capture_screenshot(owner).unwrap();
            let scale = image.width() / 160;
            let pixel = |x, y| image.get_pixel(x * scale, y * scale);
            let fill = pixel(19, 27);
            assert_ne!(fill, pixel(12, 27));
            assert_eq!(pixel(16, 27), fill, "checked edge and fill");
            let background = f32::from(pixel(12, 27)[0]);
            let contrast = f32::from(fill[0]) - background;
            let radius = 4;
            let mut cutout = 0.0;
            for y in 0..radius * scale {
                for x in 0..radius * scale {
                    let ink = image.get_pixel(16 * scale + x, 22 * scale + y)[0];
                    cutout += 1.0 - (f32::from(ink) - background) / contrast;
                }
            }
            let expected = (radius * radius) as f32 * (1.0 - std::f32::consts::FRAC_PI_4);
            let area = cutout / (scale * scale) as f32;
            assert!(
                (area - expected).abs() < 0.3,
                "4 px rounded corner, got {area} px²"
            );
        },
    );
}

#[test]
fn a_disabled_primary_button_is_no_louder_than_a_secondary_one() {
    let loudness = |name: &str, button: fn() -> Button| {
        let seen = std::cell::RefCell::new(Vec::new());
        mira_ui::snapshot_with(
            name,
            size(px(160.0), px(64.0)),
            move |window, cx| Scene::open(move |_, _| button().into_any_element(), window, cx),
            |cx, owner| {
                let image = cx.capture_screenshot(owner).unwrap();
                let scale = image.width() / 160;
                let gray = |x, y| i32::from(image.get_pixel(x * scale, y * scale)[0]);
                seen.borrow_mut().push((gray(22, 30) - gray(4, 4)).abs());
            },
        );
        seen.into_inner()
    };
    let disabled = loudness("button-disabled-primary", || {
        Button::new("install", "Install")
            .variant(Variant::Primary)
            .disabled(true)
    });
    let secondary = loudness("button-secondary", || Button::new("cancel", "Cancel"));
    for (disabled, secondary) in disabled.into_iter().zip(secondary) {
        assert!(
            0 < disabled && disabled <= secondary,
            "{disabled} vs {secondary}"
        );
    }
}

fn click(cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle, x: f32, y: f32) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};

    let position = point(px(x), px(y));
    cx.update_window(owner, |_, window, cx| {
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            window.dispatch_event(event, cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
}

#[test]
fn a_clicked_switch_animates_for_the_travel_time_then_rests_on() {
    use mira_ui::{FRAME, motion::TRAVEL};
    use std::{cell::Cell, rc::Rc};

    let on = Rc::new(Cell::new(false));
    let recording = mira_ui::observe(
        size(px(160.0), px(52.0)),
        TRAVEL * 2,
        |window, cx| {
            Scene::open(
                move |_, _| {
                    let toggled = on.clone();
                    Switch::new("relogin", "Auto relogin", on.get())
                        .on_toggle(move |value, window, _| {
                            toggled.set(value);
                            window.refresh();
                        })
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            click(cx, owner, 30.0, 30.0);
            move_pointer(cx, owner, 150.0, 48.0);
        },
    );
    let on = snapshot("switch-on", size(px(160.0), px(52.0)), |window, cx| {
        Scene::open(
            |_, _| {
                Switch::new("relogin", "Auto relogin", true)
                    .on_toggle(|_, _, _| {})
                    .into_any_element()
            },
            window,
            cx,
        )
    });
    let settled = recording.frames.last().unwrap();
    assert!(
        settled.image == image::open(&on[0]).unwrap().to_rgba8(),
        "the last frame should match the switch drawn on, {}",
        on[0].display()
    );
    let summary = recording.summary();
    let moving = recording
        .frames
        .iter()
        .filter(|frame| frame.changed > 0)
        .count();
    assert!(
        moving > 4,
        "the switch jumped instead of animating\n{summary}"
    );
    assert!(
        (TRAVEL - FRAME..=TRAVEL + FRAME).contains(&recording.settled_at()),
        "the switch should move for {TRAVEL:?}\n{summary}"
    );
}

fn progress_bar(done: usize) -> gpui::AnyElement {
    mira_ui::primitives::SegmentedProgress::new("progress", "Restoring", 100)
        .part(done, Tone::Success)
        .into_any_element()
}

fn filled_fraction(path: &std::path::Path) -> f32 {
    let image = image::open(path).unwrap().to_rgba8();
    let background = *image.get_pixel(0, 0);
    let near = |a: &image::Rgba<u8>, b: &image::Rgba<u8>, by: u8| {
        a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= by)
    };
    let track: Vec<(u32, u32)> = image
        .enumerate_pixels()
        .filter(|(_, _, pixel)| !near(pixel, &background, 8))
        .map(|(x, y, _)| (x, y))
        .collect();
    let left = track.iter().map(|(x, _)| *x).min().unwrap();
    let right = track.iter().map(|(x, _)| *x).max().unwrap();
    let top = track.iter().map(|(_, y)| *y).min().unwrap();
    let bottom = track.iter().map(|(_, y)| *y).max().unwrap();
    let row = (top + bottom) / 2;
    let fill = *image.get_pixel(left + (bottom - top), row);
    let end = (left..=right)
        .rfind(|x| near(image.get_pixel(*x, row), &fill, 32))
        .unwrap();
    (end + 1 - left) as f32 / (right + 1 - left) as f32
}

#[test]
fn a_progress_bar_glides_to_a_new_count_and_rests_on_it() {
    use mira_ui::motion::FOLLOW;
    use std::{cell::Cell, rc::Rc};

    let done = Rc::new(Cell::new(20));
    let shown = done.clone();
    let recording = mira_ui::observe(
        size(px(200.0), px(36.0)),
        FOLLOW * 10,
        |window, cx| Scene::open(move |_, _| progress_bar(shown.get()), window, cx),
        |cx, owner| {
            cx.advance_clock(std::time::Duration::from_secs(1));
            done.set(60);
            cx.update_window(owner, |_, window, _| window.refresh())
                .unwrap();
        },
    );
    let sixty = snapshot("progress-sixty", size(px(200.0), px(36.0)), |window, cx| {
        Scene::open(move |_, _| progress_bar(60), window, cx)
    });
    let filled = filled_fraction(&sixty[0]);
    assert!(
        (filled - 0.6).abs() < 0.02,
        "{} fills {filled} of its track",
        sixty[0].display()
    );
    let settled = recording.frames.last().unwrap();
    assert!(
        settled.image == image::open(&sixty[0]).unwrap().to_rgba8(),
        "the last frame should match the bar drawn at 60, {}",
        sixty[0].display()
    );
    let summary = recording.summary();
    let moving = recording
        .frames
        .iter()
        .filter(|frame| frame.changed > 0)
        .count();
    assert!(moving > 8, "the bar jumped instead of gliding\n{summary}");
    assert!(
        recording.settled_at() < FOLLOW * 8,
        "the bar kept moving after it reached 60\n{summary}"
    );
    assert_eq!(
        settled.callbacks, 0,
        "the bar kept requesting frames after it settled\n{summary}"
    );
}

#[test]
fn a_progress_bar_scrolled_out_of_view_requests_no_frames() {
    use std::{cell::Cell, rc::Rc};

    let done = Rc::new(Cell::new(20));
    let shown = done.clone();
    let recording = mira_ui::observe(
        size(px(200.0), px(36.0)),
        mira_ui::motion::FOLLOW * 4,
        |window, cx| {
            Scene::open(
                move |_, _| {
                    div()
                        .size_full()
                        .overflow_hidden()
                        .child(div().h(px(100.0)))
                        .child(progress_bar(shown.get()))
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            done.set(60);
            cx.update_window(owner, |_, window, _| window.refresh())
                .unwrap();
        },
    );
    assert!(
        recording.frames.iter().all(|frame| frame.callbacks == 0),
        "{}",
        recording.summary()
    );
}

#[test]
fn a_hovered_path_rewinds_to_its_start_reads_through_and_rests_on_its_end() {
    use mira_ui::{
        FRAME,
        primitives::marquee::{HOLD, INTENT, Marquee, REWIND},
    };
    use std::time::Duration;

    let lead = INTENT + REWIND + HOLD;
    let recording = mira_ui::observe(
        size(px(200.0), px(40.0)),
        lead + Duration::from_secs(4),
        |window, cx| {
            Scene::open(
                |_, _| {
                    div()
                        .w(px(168.0))
                        .child(Marquee::new(
                            "path",
                            "~/Library/Application Support/Mira/scripts/daily.ts",
                        ))
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| hover(cx, owner, 60.0, 22.0),
    );
    let summary = recording.summary();
    let changed = |from: Duration, to: Duration| {
        recording
            .frames
            .iter()
            .filter(|frame| frame.at > from && frame.at <= to && frame.changed > 0)
            .count()
    };
    assert_eq!(
        changed(Duration::ZERO, INTENT - FRAME),
        0,
        "a pointer passing over shouldn't move the path\n{summary}"
    );
    assert!(
        changed(INTENT, INTENT + REWIND) > 4,
        "the path should slide back to its start\n{summary}"
    );
    assert_eq!(
        changed(INTENT + REWIND + FRAME, lead - FRAME),
        0,
        "the path should hold at its start\n{summary}"
    );
    assert!(
        changed(lead, lead + Duration::from_secs(1)) > 30,
        "the path should scroll while it's read\n{summary}"
    );
    let settled = recording.settled_at();
    assert!(
        settled > lead + Duration::from_secs(1) && settled < lead + Duration::from_secs(4),
        "the path should stop once its end shows\n{summary}"
    );
}

#[test]
fn snapshot_menu() {
    scene("menu", 520.0, 360.0, |_, _| {
        div()
            .flex()
            .gap(px(12.0))
            .child(
                DropdownMenu::new("sources")
                    .default_open(true)
                    .trigger(
                        Button::new("sources", "Sources")
                            .start_slot(Dot::new(Tone::Danger))
                            .end_slot(Icon::ChevronDown),
                    )
                    .items(|_, _| {
                        vec![
                            MenuItem::switch("Auto zone", true, |_, _| {}),
                            MenuItem::separator(),
                            MenuItem::header("Map"),
                            MenuItem::radio("Ledgermayne", true, |_, _| {}).shortcut("⌘1"),
                            MenuItem::radio("Moreskulls", false, |_, _| {}).shortcut("⌘2"),
                            MenuItem::radio("Darkcarnax", false, |_, _| {}).end_slot("Event"),
                            MenuItem::separator(),
                            MenuItem::action("aqw-community", |_, _| {})
                                .start_slot(Dot::new(Tone::Danger))
                                .description("Can't read this folder"),
                            MenuItem::submenu(
                                "Packages",
                                vec![MenuItem::action("Install package…", |_, _| {})],
                            ),
                            MenuItem::action("Move to Trash", |_, _| {}).danger(),
                            MenuItem::action("Remove account…", |_, _| {})
                                .danger()
                                .disabled(true)
                                .description("Close this account's tab before removing it."),
                        ]
                    }),
            )
            .child(
                Select::new(
                    "room",
                    "Room",
                    vec![
                        SelectOption::new("Ledgermayne").description("Default room"),
                        SelectOption::new("Moreskulls"),
                    ],
                    Some(0),
                )
                .width(px(180.0)),
            )
            .into_any_element()
    });

    mira_ui::snapshot_with(
        "menu-dismiss-hover",
        size(px(292.0), px(176.0)),
        |window, cx| {
            Scene::open(
                |_, _| {
                    DropdownMenu::new("recent")
                        .default_open(true)
                        .width(px(260.0))
                        .trigger(Button::new("run", "Run script").size(Size::Small))
                        .items(|_, _| {
                            vec![
                                MenuItem::header("Recent"),
                                MenuItem::action("daily.ts", |_, _| {})
                                    .description("~/Mira/scripts/ultras")
                                    .dismiss("Remove from recent", |_, _| {}),
                                MenuItem::separator(),
                                MenuItem::action("Choose a file…", |_, _| {}),
                            ]
                        })
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            hover(cx, owner, 75.0, 98.0);
            let row = cx.capture_screenshot(owner).unwrap();
            hover(cx, owner, 75.0, 146.0);
            move_pointer(cx, owner, 255.0, 98.0);
            let dismiss = cx.capture_screenshot(owner).unwrap();
            let scale = row.width() / 292;
            let glyph = (255 * scale, 98 * scale);
            assert!(
                row[glyph][0].abs_diff(dismiss[glyph][0]) >= 40,
                "the × must take its hover ink on the first pointer move"
            );
            let sample = (262 * scale, 98 * scale);
            let before = row[sample][0];
            let after = dismiss[sample][0];
            assert!(
                before.abs_diff(after) >= 20,
                "hovering the dismiss button must distinguish its fill from the row ({before} to {after})"
            );
        },
    );
}

#[test]
fn snapshot_select_opens_immediately_on_the_side_with_room() {
    use gpui::{MouseButton, MouseDownEvent, PlatformInput};
    use std::time::Duration;

    let options = ["Direct", "Hold", "Double press"];
    // The first trigger has room on both sides, with slightly more room above.
    for (name, trigger_top, below, menu) in [
        ("select-below", 108, true, false),
        ("select-above", 172, false, false),
        ("menu-below", 108, true, true),
        ("menu-above", 172, false, true),
    ] {
        mira_ui::snapshot_with(
            name,
            size(px(184.0), px(240.0)),
            |window, cx| {
                Scene::open(
                    move |_, _| {
                        let trigger = if menu {
                            DropdownMenu::new("quit")
                                .width(px(136.0))
                                .trigger(Button::new("quit-trigger", "Quit shortcut").w(px(136.0)))
                                .items(move |_, _| {
                                    options
                                        .map(|option| MenuItem::action(option, |_, _| {}))
                                        .into()
                                })
                                .into_any_element()
                        } else {
                            Select::new("quit", "Quit shortcut", options, Some(2))
                                .width(px(136.0))
                                .into_any_element()
                        };
                        div()
                            .pt(px((trigger_top - 16) as f32))
                            .child(trigger)
                            .into_any_element()
                    },
                    window,
                    cx,
                )
            },
            |cx, owner| {
                move_pointer(cx, owner, 112.0, trigger_top as f32 + 14.0);
                let closed = cx.capture_screenshot(owner).unwrap();
                let first = cx
                    .update_window(owner, |_, window, cx| {
                        cx.set_reduce_motion(false);
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: point(px(112.0), px(trigger_top as f32 + 14.0)),
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                        window.draw(cx).clear(cx);
                        window.render_to_image().unwrap()
                    })
                    .unwrap();
                cx.advance_clock(Duration::from_millis(150));
                cx.update_window(owner, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                let open = cx.capture_screenshot(owner).unwrap();
                assert!(first == open, "{name} moved or faded after its first frame");

                let scale = open.width() / 184;
                let stride = open.width() * 4 * scale;
                let above_end = ((trigger_top - 8) * stride) as usize;
                let below_start = ((trigger_top + 28 + 8) * stride) as usize;
                let changed_above = open.as_raw()[..above_end] != closed.as_raw()[..above_end];
                let changed_below = open.as_raw()[below_start..] != closed.as_raw()[below_start..];
                assert_eq!((changed_above, changed_below), (!below, below), "{name}");
            },
        );
    }
}

#[test]
fn snapshot_popover() {
    fn options(open: bool) -> gpui::AnyElement {
        div()
            .flex()
            .child(
                Popover::new("options")
                    .default_open(open)
                    .trigger(Button::new("options", "Options").end_slot(Icon::ChevronDown))
                    .content(|_, _, _| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(Switch::new("safe", "Safe start", true))
                            .child(Switch::new("restart", "Restart on failure", false))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    snapshot("popover", size(px(420.0), px(260.0)), |window, cx| {
        Scene::open(|_, _| options(true), window, cx)
    });
    mira_ui::snapshot_with(
        "popover-toggled",
        size(px(420.0), px(260.0)),
        |window, cx| Scene::open(|_, _| options(false), window, cx),
        |cx, owner| {
            use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

            cx.update(|cx| cx.set_reduce_motion(false));
            let at = point(px(45.0), px(30.0));
            let click = |cx: &mut gpui::HeadlessAppContext| {
                cx.update_window(owner, |_, window, cx| {
                    for input in [
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: at,
                            click_count: 1,
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: at,
                            click_count: 1,
                            ..Default::default()
                        }),
                    ] {
                        window.dispatch_event(input, cx);
                    }
                })
                .unwrap();
            };
            let panel = |cx: &mut gpui::HeadlessAppContext| {
                cx.update_window(owner, |_, window, cx| {
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                    let scale = window.scale_factor();
                    window
                        .painted_quads()
                        .into_iter()
                        .map(|quad| quad.bounds.size.width.as_f32() / scale)
                        .find(|width| (270.0..=290.0).contains(width))
                })
                .unwrap()
            };
            move_pointer(cx, owner, 45.0, 30.0);
            assert_eq!(panel(cx), None);
            click(cx);
            assert_eq!(
                panel(cx),
                Some(288.0),
                "the first frame after a click paints the whole popover"
            );
            click(cx);
            assert_eq!(panel(cx), None, "the popover closes without a fade");
        },
    );
}

#[test]
fn right_clicking_a_tab_opens_its_menu_without_pressing_it() {
    mira_ui::snapshot_with(
        "tab-right-click",
        size(px(240.0), px(160.0)),
        |window, cx| {
            Scene::open(
                |_, _| {
                    div()
                        .w(px(180.0))
                        .child(
                            Tabs::new("setups", "Setups", 2, |index| {
                                Tab::new(["Daily", "Warlord farm"][index])
                                    .menu(|_, _| vec![MenuItem::action("Edit", |_, _| {})])
                            })
                            .vertical()
                            .selected(0)
                            .on_select(|_, _, _| {}),
                        )
                        .into_any_element()
                },
                window,
                cx,
            )
        },
        |cx, owner| {
            use gpui::{MouseButton, MouseDownEvent, PlatformInput, point};

            hover(cx, owner, 60.0, 70.0);
            let image = cx.capture_screenshot(owner).unwrap();
            let scale = image.width() / 240;
            let hovered = *image.get_pixel(30 * scale, 62 * scale);
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Right,
                        position: point(px(60.0), px(70.0)),
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.refresh();
            })
            .unwrap();
            cx.run_until_parked();
            let image = cx.capture_screenshot(owner).unwrap();
            assert_eq!(
                *image.get_pixel(30 * scale, 62 * scale),
                hovered,
                "a right-click leaves the row's hover fill"
            );
        },
    );
}

#[test]
fn a_qr_code_reads_back_as_its_text_in_both_themes() {
    let link =
        "https://studio.tail1234ab.ts.net:8443/pair#0123456789abcdefghijABCDEFGHIJ-_0123456789ab";
    for path in snapshot("qr-code", size(px(260.0), px(260.0)), move |window, cx| {
        Scene::open(
            move |_, _| {
                mira_ui::primitives::QrCode::new("Pairing link", link)
                    .unwrap()
                    .into_any_element()
            },
            window,
            cx,
        )
    }) {
        let image = image::open(&path).unwrap().to_luma8();
        let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
            image.width() as usize,
            image.height() as usize,
            |x, y| image.get_pixel(x as u32, y as u32)[0],
        );
        let grids = prepared.detect_grids();
        assert_eq!(grids.len(), 1, "{}", path.display());
        assert_eq!(grids[0].decode().unwrap().1, link, "{}", path.display());
    }
}

#[test]
fn search_clear_button_is_quiet_until_hovered() {
    use mira_ui::primitives::Input;

    let width = 260;
    let open = |window: &mut Window, cx: &mut gpui::App| {
        let input = cx.new(|cx| {
            let mut input = Input::new("Search", cx).search();
            input.set_text("axas", cx);
            input
        });
        Scene::open(move |_, _| input.clone().into_any_element(), window, cx)
    };
    let window = size(px(width as f32), px(60.0));
    snapshot("search-clear", window, open);
    mira_ui::snapshot_with("search-clear-hover", window, open, |cx, owner| {
        let rest = cx.capture_screenshot(owner).unwrap();
        hover(cx, owner, 230.0, 30.0);
        let hovered = cx.capture_screenshot(owner).unwrap();
        let scale = rest.width() / width;
        let field = (200 * scale, 24 * scale);
        let face = (224 * scale, 24 * scale);
        let glyph = (230 * scale, 30 * scale);
        assert!(
            rest[field][0].abs_diff(rest[face][0]) <= 2,
            "the button must leave the field's fill untouched at rest"
        );
        assert!(
            rest[face][0].abs_diff(hovered[face][0]) >= 10,
            "hovering the button must show its fill"
        );
        assert!(
            rest[glyph][0].abs_diff(hovered[glyph][0]) >= 40,
            "the × must take its hover ink"
        );
    });
}

#[test]
fn list_keeps_its_inset_when_the_keyboard_reaches_the_last_row() {
    use gpui::Keystroke;
    use mira_ui::primitives::VirtualList;

    fn rows(index: usize) -> ListItem {
        ListItem::new("army.ts")
            .description("~/Mira/scripts")
            .start_slot((index + 1).to_string())
    }

    for (name, kind) in [
        ("list-end", 0),
        ("list-sortable-end", 1),
        ("list-virtual-end", 2),
    ] {
        mira_ui::snapshot_with(
            name,
            size(px(320.0), px(360.0)),
            move |window, cx| {
                Scene::open(
                    move |window, cx| {
                        let theme = cx.theme().clone();
                        let selected = window.use_keyed_state("selected", cx, |_, _| 0usize);
                        let index = *selected.read(cx);
                        let select = move |index: usize, _: &mut Window, cx: &mut gpui::App| {
                            selected.update(cx, |selected, cx| {
                                *selected = index;
                                cx.notify();
                            });
                        };
                        let list = match kind {
                            2 => VirtualList::new("queue", "Queue", 20, rows)
                                .selected(Some(index))
                                .fill()
                                .flush()
                                .on_select(select)
                                .into_any_element(),
                            _ => {
                                let list = List::new("queue", "Queue", 20, rows)
                                    .selected(Some(index))
                                    .fill()
                                    .flush()
                                    .on_select(select);
                                match kind {
                                    1 => list.on_reorder(|_, _, _, _| {}),
                                    _ => list,
                                }
                                .into_any_element()
                            }
                        };
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(list)
                            .child(theme.footer().child("Footer"))
                            .into_any_element()
                    },
                    window,
                    cx,
                )
            },
            move |cx, owner| {
                for key in ["tab", "end"] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                let image = cx.capture_screenshot(owner).unwrap();
                let scale = image.width() / 320;
                let x = 250 * scale;
                let background = *image.get_pixel(x, image.height() - 1);
                let column: Vec<_> = (0..image.height())
                    .rev()
                    .map(|y| *image.get_pixel(x, y))
                    .collect();
                let border = column
                    .iter()
                    .position(|pixel| *pixel != background)
                    .expect("the footer border");
                let line = column[border];
                let above = border
                    + column[border..]
                        .iter()
                        .position(|pixel| *pixel != line)
                        .expect("the space above the footer border");
                assert!(
                    column[above..above + 4 * scale as usize]
                        .iter()
                        .all(|pixel| *pixel == background),
                    "{name}: the last row touches the footer"
                );
            },
        );
    }
}

fn release_card(features: usize, fixes: usize) -> mira_ui::primitives::HoverCard {
    use mira_ui::primitives::{Align, HoverCard, Placement, Side};

    let sentence = |kind: &str, index: usize| match index % 3 {
        0 => format!("{kind} {} in one line.", index + 1),
        1 => format!(
            "{kind} {} in a longer sentence that wraps onto a second line.",
            index + 1
        ),
        _ => format!("{kind} {}.", index + 1),
    };
    let card = HoverCard::new("update", "Update available. Click to download.")
        .placement(Placement::new(Side::Bottom, Align::Start))
        .row("Version", "1.4.0 → 1.5.0", Tone::Neutral)
        .heading("New")
        .note(
            Some("Feature with setup.".into()),
            "Open it from Windows → Panel → + to try it.",
        );
    let card = (1..features).fold(card, |card, index| {
        card.note(None, sentence("Feature", index))
    });
    let card = (0..fixes).fold(card.heading("Bugfixes and improvements"), |card, index| {
        card.note(None, sentence("Fix", index))
    });
    card.link("Release notes", "https://example.com")
}

#[test]
fn a_hover_card_groups_its_notes_under_headings_and_scrolls_a_long_list() {
    use gpui::{PlatformInput, ScrollDelta, ScrollEvent};
    use std::time::Duration;

    let open = |cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle| {
        for x in [30.0, 31.0, 30.0] {
            move_pointer(cx, owner, x, 30.0);
            cx.advance_clock(Duration::from_secs(1));
        }
    };
    let scene = |features: usize, fixes: usize| {
        move |window: &mut Window, cx: &mut gpui::App| {
            Scene::open(
                move |_, cx| {
                    div()
                        .size(px(28.0))
                        .flex()
                        .child(
                            release_card(features, fixes)
                                .child(div().size_full().bg(cx.theme().muted)),
                        )
                        .into_any_element()
                },
                window,
                cx,
            )
        }
    };
    let size = size(px(360.0), px(460.0));
    mira_ui::snapshot_with("hover-card-notes-headings", size, scene(2, 2), open);
    mira_ui::snapshot_with("hover-card-notes-long", size, scene(8, 24), open);
    mira_ui::snapshot_with(
        "hover-card-notes-long-scrolled",
        size,
        scene(8, 24),
        move |cx, owner| {
            open(cx, owner);
            move_pointer(cx, owner, 150.0, 300.0);
            let top = cx.capture_screenshot(owner).unwrap();
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(150.0), px(300.0)),
                        delta: ScrollDelta::Pixels(point(px(0.0), px(-10_000.0))),
                        ..Default::default()
                    }),
                    cx,
                );
                window.refresh();
            })
            .unwrap();
            cx.run_until_parked();
            let scrolled = cx.capture_screenshot(owner).unwrap();
            let rows = |image: &image::RgbaImage, from: u32, to: u32| {
                (from * 2..to * 2)
                    .flat_map(|y| (0..image.width()).map(move |x| *image.get_pixel(x, y)))
                    .collect::<Vec<_>>()
            };
            assert!(
                rows(&scrolled, 50, 80) == rows(&top, 50, 80),
                "the card stays open while the wheel turns over it"
            );
            assert!(
                rows(&scrolled, 200, 320) != rows(&top, 200, 320),
                "the wheel scrolls a long list of notes"
            );
        },
    );
}

fn open_tabs(picked: &'static [usize]) -> gpui::AnyElement {
    let names = ["Artix", "Alt 1", "Alt 2", "Alt 3", "Alt 4"];
    Tabs::new("tabs", "Tabs", names.len(), move |index| {
        Tab::new(names[index]).description("Daily quests")
    })
    .vertical()
    .selected(0)
    .picked(picked.into())
    .on_select(|_, _, _| {})
    .on_move(|_, _, _, _| {})
    .into_any_element()
}

#[test]
fn picked_tabs_lift_together_and_the_rest_ease_aside() {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput};
    use mira_ui::{FRAME, motion::TRAVEL};

    let recording = mira_ui::record(
        "tabs-lift-together",
        size(px(208.0), px(320.0)),
        TRAVEL * 2,
        |window, cx| Scene::open(|_, _| open_tabs(&[0, 2]), window, cx),
        |cx, owner| {
            let mut send = |event: PlatformInput| {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
                cx.run_until_parked();
            };
            send(PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(60.0), px(30.0)),
                click_count: 1,
                ..Default::default()
            }));
            for y in [40.0, 90.0, 140.0] {
                send(PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(60.0), px(y)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::none(),
                }));
            }
        },
    );
    let moving = recording.frames.iter().filter(|f| f.changed > 0).count();
    assert!(moving > 4, "the rows jumped aside in {moving} frames");
    assert!(recording.settled_at() <= TRAVEL + FRAME * 2);
}

#[derive(Default)]
struct Landing {
    names: Vec<&'static str>,
    guests: Option<mira_ui::primitives::Guests>,
}

fn landing_tabs(landing: &Rc<RefCell<Landing>>) -> gpui::AnyElement {
    let (names, guests) = {
        let landing = landing.borrow();
        (landing.names.clone(), landing.guests.clone())
    };
    let landing = landing.clone();
    let tabs = Tabs::new("tabs", "Tabs", names.len(), move |index| {
        Tab::new(names.get(index).copied().unwrap_or("Guest")).description("Daily quests")
    })
    .vertical()
    .selected(0)
    .on_select(|_, _, _| {})
    .on_move(|_, _, _, _| {})
    .hosts(guests, move |at, window, _| {
        let mut landing = landing.borrow_mut();
        landing.guests = None;
        landing.names.splice(at..at, ["Guest 1", "Guest 2"]);
        window.refresh();
    });
    div().w(px(192.0)).child(tabs).into_any_element()
}

#[test]
fn a_gap_eases_open_for_guests_who_glide_into_it_once_released() {
    use gpui::{Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, PlatformInput};
    use mira_ui::{
        FRAME,
        motion::{SETTLE, TRAVEL},
        primitives::Guests,
    };

    let hand = point(px(200.0), px(140.0));
    for (name, released, lasts) in [
        ("tabs-gap-opens", false, SETTLE.max(TRAVEL)),
        ("tabs-guests-land", true, SETTLE),
    ] {
        let landing = Rc::new(RefCell::new(Landing {
            names: vec!["Artix", "Alt 1", "Alt 2", "Alt 3"],
            guests: None,
        }));
        let shown = landing.clone();
        let recording = mira_ui::record(
            name,
            size(px(360.0), px(320.0)),
            lasts * 2,
            move |window, cx| Scene::open(move |_, _| landing_tabs(&shown), window, cx),
            |cx, owner| {
                cx.run_until_parked();
                cx.update(|cx| cx.set_reduce_motion(released));
                landing.borrow_mut().guests = Some(Guests {
                    sizes: vec![size(px(192.0), px(46.0)); 2].into(),
                    grabbed: 0,
                    grab: point(px(60.0), px(23.0)),
                });
                let mut send = |event: PlatformInput| {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(event, cx);
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                };
                send(PlatformInput::MouseMove(MouseMoveEvent {
                    position: hand,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::none(),
                }));
                if !released {
                    return;
                }
                cx.update(|cx| cx.set_reduce_motion(false));
                cx.update_window(owner, |_, window, cx| {
                    let event = MouseUpEvent {
                        button: MouseButton::Left,
                        position: hand,
                        modifiers: Modifiers::none(),
                        click_count: 1,
                    };
                    window.dispatch_event(PlatformInput::MouseUp(event), cx);
                })
                .unwrap();
                cx.run_until_parked();
            },
        );
        let moving = recording.frames.iter().filter(|f| f.changed > 0).count();
        assert!(moving > 4, "{name} jumped within {moving} frames");
        assert!(recording.settled_at() <= lasts + FRAME * 2);
    }
}
