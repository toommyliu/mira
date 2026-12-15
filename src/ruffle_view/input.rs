use crate::ruffle::view::{
    Key, KeyCode, Modifiers, MouseButton, NamedKey, StageFit, StagePoint, ViewEvent, Viewport,
};
use gpui::{Bounds, Keystroke, Pixels, ScrollDelta, px, size};
use ruffle_core::{StageAlign, events::MouseWheelDelta};

#[derive(Default)]
pub(super) struct Mouse {
    pressed: Vec<gpui::MouseButton>,
    swallowed: Vec<gpui::MouseButton>,
    click_count: usize,
    tile_selected: bool,
}

pub(super) enum Press {
    Game(ViewEvent),
    ShowSingle,
}

impl Mouse {
    pub(super) fn select_tile(&mut self) {
        self.click_count = 0;
        self.tile_selected = true;
    }

    pub(super) fn down(&mut self, event: &gpui::MouseDownEvent, bounds: Bounds<Pixels>) -> Press {
        self.swallowed.retain(|button| *button != event.button);
        if std::mem::take(&mut self.tile_selected)
            && event.button == gpui::MouseButton::Left
            && event.click_count == 2
        {
            self.swallow(event.button);
            return Press::ShowSingle;
        }
        if !self.pressed.contains(&event.button) {
            self.pressed.push(event.button);
        }
        self.click_count = event.click_count.min(self.click_count + 1);
        Press::Game(ViewEvent::MouseDown {
            at: stage_point(event.position, bounds),
            button: button(event.button),
            clicks: self.click_count,
        })
    }

    pub(super) fn up(
        &mut self,
        event: &gpui::MouseUpEvent,
        bounds: Bounds<Pixels>,
        over_game: bool,
    ) -> Option<ViewEvent> {
        let owned = self.pressed.contains(&event.button);
        self.pressed.retain(|button| *button != event.button);
        if let Some(index) = self
            .swallowed
            .iter()
            .position(|button| *button == event.button)
        {
            self.swallowed.swap_remove(index);
            return None;
        }
        (owned || over_game).then(|| ViewEvent::MouseUp {
            at: stage_point(event.position, bounds),
            button: button(event.button),
        })
    }

    pub(super) fn swallow(&mut self, button: gpui::MouseButton) {
        self.swallowed.push(button);
    }

    pub(super) fn dragging(&self, button: Option<gpui::MouseButton>) -> bool {
        button.is_some_and(|button| self.pressed.contains(&button))
    }
}

pub(super) fn key(keystroke: &Keystroke) -> Option<Key> {
    let character = |text: &str| {
        let mut chars = text.chars();
        let c = chars.next()?;
        (chars.next().is_none() && !c.is_control()).then_some(c)
    };
    let code = keystroke
        .key_char
        .as_deref()
        .and_then(character)
        .map(KeyCode::Char)
        .or_else(|| named(&keystroke.key).map(KeyCode::Named))
        .or_else(|| (keystroke.key == "space").then_some(KeyCode::Char(' ')))
        .or_else(|| character(&keystroke.key).map(KeyCode::Char))?;
    Some(Key {
        code,
        modifiers: modifiers(keystroke.modifiers),
    })
}

fn named(name: &str) -> Option<NamedKey> {
    Some(match name {
        "enter" => NamedKey::Enter,
        "tab" => NamedKey::Tab,
        "backspace" => NamedKey::Backspace,
        "delete" => NamedKey::Delete,
        "escape" => NamedKey::Escape,
        "insert" => NamedKey::Insert,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        "left" => NamedKey::ArrowLeft,
        "right" => NamedKey::ArrowRight,
        "up" => NamedKey::ArrowUp,
        "down" => NamedKey::ArrowDown,
        "shift" => NamedKey::Shift,
        "control" => NamedKey::Control,
        "alt" => NamedKey::Alt,
        "command" => NamedKey::Command,
        "capslock" => NamedKey::CapsLock,
        "f1" => NamedKey::F1,
        "f2" => NamedKey::F2,
        "f3" => NamedKey::F3,
        "f4" => NamedKey::F4,
        "f5" => NamedKey::F5,
        "f6" => NamedKey::F6,
        "f7" => NamedKey::F7,
        "f8" => NamedKey::F8,
        "f9" => NamedKey::F9,
        "f10" => NamedKey::F10,
        "f11" => NamedKey::F11,
        "f12" => NamedKey::F12,
        "f13" => NamedKey::F13,
        "f14" => NamedKey::F14,
        "f15" => NamedKey::F15,
        "f16" => NamedKey::F16,
        "f17" => NamedKey::F17,
        "f18" => NamedKey::F18,
        "f19" => NamedKey::F19,
        "f20" => NamedKey::F20,
        "f21" => NamedKey::F21,
        "f22" => NamedKey::F22,
        "f23" => NamedKey::F23,
        "f24" => NamedKey::F24,
        _ => return None,
    })
}

fn modifiers(modifiers: gpui::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        control: modifiers.control,
        alt: modifiers.alt,
        command: modifiers.platform,
    }
}

pub(super) fn modifier_keys(before: gpui::Modifiers, after: gpui::Modifiers) -> Vec<ViewEvent> {
    [
        (before.shift, after.shift, NamedKey::Shift),
        (before.control, after.control, NamedKey::Control),
        (before.alt, after.alt, NamedKey::Alt),
        (before.platform, after.platform, NamedKey::Command),
    ]
    .into_iter()
    .filter(|(before, after, _)| before != after)
    .map(|(_, pressed, code)| {
        let key = Key {
            code: KeyCode::Named(code),
            modifiers: modifiers(after),
        };
        if pressed {
            ViewEvent::KeyDown(key)
        } else {
            ViewEvent::KeyUp(key)
        }
    })
    .collect()
}

pub(super) fn button(button: gpui::MouseButton) -> MouseButton {
    match button {
        gpui::MouseButton::Left => MouseButton::Left,
        gpui::MouseButton::Right => MouseButton::Right,
        gpui::MouseButton::Middle => MouseButton::Middle,
        _ => MouseButton::Other,
    }
}

pub(super) fn stage_point(position: gpui::Point<Pixels>, bounds: Bounds<Pixels>) -> StagePoint {
    let relative = position - bounds.origin;
    StagePoint {
        x: f64::from(relative.x) / f64::from(bounds.size.width),
        y: f64::from(relative.y) / f64::from(bounds.size.height),
    }
}

pub(super) fn wheel(delta: ScrollDelta, scale: f32) -> MouseWheelDelta {
    match delta {
        ScrollDelta::Lines(lines) => MouseWheelDelta::Lines(lines.y.into()),
        ScrollDelta::Pixels(pixels) => {
            MouseWheelDelta::Pixels(f64::from(f32::from(pixels.y)) * f64::from(scale))
        }
    }
}

pub(super) fn viewport(bounds: Bounds<Pixels>, scale: f32) -> Option<Viewport> {
    Viewport::new(bounds.size.width.into(), bounds.size.height.into(), scale)
}

pub(super) fn stage_bounds(
    area: Bounds<Pixels>,
    stage: Option<StageFit>,
    scale: f32,
) -> Bounds<Pixels> {
    if !scale.is_finite()
        || scale <= 0.0
        || area.size.width <= px(0.0)
        || area.size.height <= px(0.0)
    {
        return area;
    }
    let left = (f32::from(area.origin.x) * scale).ceil();
    let top = (f32::from(area.origin.y) * scale).ceil();
    let right = (f32::from(area.origin.x + area.size.width) * scale)
        .floor()
        .max(left + 1.0);
    let bottom = (f32::from(area.origin.y + area.size.height) * scale)
        .floor()
        .max(top + 1.0);
    let width = right - left;
    let height = bottom - top;
    let Some(stage) = stage else {
        return Bounds::new(
            gpui::point(px(left / scale), px(top / scale)),
            size(px(width / scale), px(height / scale)),
        );
    };
    let (stage_width, stage_height) = (stage.width.get() as f32, stage.height.get() as f32);
    let fit = (width / stage_width).min(height / stage_height);
    let fit_width = (stage_width * fit).round().clamp(1.0, width);
    let fit_height = (stage_height * fit).round().clamp(1.0, height);
    let offset = |free: f32, start: StageAlign, end: StageAlign| {
        if stage.align.contains(start) {
            0.0
        } else if stage.align.contains(end) {
            free.floor()
        } else {
            (free / 2.0).floor()
        }
    };
    let x = offset(width - fit_width, StageAlign::LEFT, StageAlign::RIGHT);
    let y = offset(height - fit_height, StageAlign::TOP, StageAlign::BOTTOM);
    Bounds::new(
        gpui::point(px((left + x) / scale), px((top + y) / scale)),
        size(px(fit_width / scale), px(fit_height / scale)),
    )
}

pub(super) fn utf16_to_byte(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (byte, c) in text.char_indices() {
        units += c.len_utf16();
        if units > offset {
            return byte;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    fn stage(align: StageAlign) -> Option<StageFit> {
        Some(StageFit {
            width: NonZeroU32::new(958).unwrap(),
            height: NonZeroU32::new(550).unwrap(),
            align,
        })
    }

    #[test]
    fn player_takes_the_stage_aspect_centered_on_whole_device_pixels() {
        let scale = 2.0;
        let areas = [
            Bounds::new(
                gpui::point(px(208.0), px(40.0)),
                size(px(1232.0), px(860.0)),
            ),
            Bounds::new(gpui::point(px(0.0), px(40.0)), size(px(1440.0), px(860.0))),
            Bounds::new(gpui::point(px(0.0), px(40.0)), size(px(700.0), px(900.0))),
            Bounds::new(gpui::point(px(0.0), px(40.0)), size(px(1917.5), px(540.5))),
        ];
        for area in areas {
            let player = stage_bounds(area, stage(StageAlign::empty()), scale);
            let device = |value: Pixels| f32::from(value) * scale;
            for edge in [player.left(), player.top(), player.right(), player.bottom()] {
                assert_eq!(device(edge), device(edge).round(), "{area:?} -> {player:?}");
            }
            let (width, height) = (device(player.size.width), device(player.size.height));
            assert!(
                (width * 550.0 - height * 958.0).abs() <= 958.0,
                "{area:?} -> {player:?}"
            );
            let gaps = [
                device(player.left() - area.left()),
                device(area.right() - player.right()),
                device(player.top() - area.top()),
                device(area.bottom() - player.bottom()),
            ];
            assert!(gaps.iter().all(|gap| *gap >= 0.0), "{area:?} -> {player:?}");
            assert!(gaps[0].min(gaps[2]) == 0.0, "{area:?} -> {player:?}");
            assert!((gaps[0] - gaps[1]).abs() <= 1.0, "{area:?} -> {player:?}");
            assert!((gaps[2] - gaps[3]).abs() <= 1.0, "{area:?} -> {player:?}");
        }
    }

    #[test]
    fn aligned_stage_sits_against_its_edges() {
        let area = Bounds::new(
            gpui::point(px(208.0), px(40.0)),
            size(px(1232.0), px(400.0)),
        );
        let left = stage_bounds(area, stage(StageAlign::LEFT), 2.0);
        assert_eq!(left.origin, area.origin);
        assert!(left.right() < area.right());
        let right = stage_bounds(area, stage(StageAlign::RIGHT), 2.0);
        assert_eq!(right.right(), area.right());
        assert_eq!(right.top(), area.top());
        assert!(right.left() > area.left());
    }

    #[test]
    fn stage_without_a_fixed_aspect_fills_the_area() {
        let area = Bounds::new(
            gpui::point(px(208.0), px(40.0)),
            size(px(1232.0), px(860.0)),
        );
        assert_eq!(stage_bounds(area, None, 2.0), area);
    }

    #[test]
    fn fractional_grid_tile_snaps_all_edges_to_whole_device_pixels() {
        let scale = 2.0;
        let area = Bounds::new(
            gpui::point(px(333.33334), px(40.33334)),
            size(px(333.33334), px(240.33334)),
        );
        for stage in [None, stage(StageAlign::empty())] {
            let player = stage_bounds(area, stage, scale);
            let device = |value: Pixels| f32::from(value) * scale;
            for edge in [player.left(), player.top(), player.right(), player.bottom()] {
                assert_eq!(
                    device(edge),
                    device(edge).round(),
                    "{stage:?} -> {player:?}"
                );
            }
            assert!(player.left() >= area.left());
            assert!(player.top() >= area.top());
            assert!(player.right() <= area.right());
            assert!(player.bottom() <= area.bottom());
        }
    }

    #[test]
    fn trackpad_scroll_scales_by_window_scale_factor() {
        use crate::ruffle::view::{Effect, translate};
        let viewport = Viewport::new(800., 400., 2.).unwrap();
        let scroll = ScrollDelta::Pixels(gpui::point(px(0.), px(6.)));
        let mut effects = Vec::new();
        translate(ViewEvent::Wheel(wheel(scroll, 2.)), viewport, &mut effects);
        let [Effect::Event(ruffle_core::PlayerEvent::MouseWheel { delta })] = effects.as_slice()
        else {
            panic!("expected one scroll event");
        };
        assert_eq!(*delta, MouseWheelDelta::Pixels(12.0));
    }

    fn game_bounds() -> Bounds<Pixels> {
        Bounds::new(Default::default(), size(px(400.), px(320.)))
    }

    #[test]
    fn game_press_keeps_its_release_when_a_repainted_hud_covers_the_pointer() {
        for button in [gpui::MouseButton::Left, gpui::MouseButton::Middle] {
            let mut mouse = Mouse::default();
            let bounds = game_bounds();
            let down = gpui::MouseDownEvent {
                button,
                position: gpui::point(gpui::px(100.0), gpui::px(100.0)),
                click_count: 1,
                ..Default::default()
            };
            assert!(matches!(
                mouse.down(&down, bounds),
                Press::Game(ViewEvent::MouseDown { .. })
            ));
            assert!(mouse.dragging(Some(button)));
            let up = gpui::MouseUpEvent {
                button,
                position: gpui::point(gpui::px(800.0), gpui::px(80.0)),
                ..Default::default()
            };
            assert_eq!(
                mouse.up(&up, bounds, false),
                Some(ViewEvent::MouseUp {
                    at: StagePoint { x: 2.0, y: 0.25 },
                    button: super::button(button),
                })
            );
            assert!(!mouse.dragging(Some(button)));
            assert!(mouse.up(&up, bounds, false).is_none());
        }
    }

    #[test]
    fn hud_releases_do_not_claim_or_clear_a_different_game_press() {
        let mut mouse = Mouse::default();
        let bounds = game_bounds();
        let hud_release = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            ..Default::default()
        };
        assert!(mouse.up(&hud_release, bounds, false).is_none());
        mouse.down(
            &gpui::MouseDownEvent {
                button: gpui::MouseButton::Middle,
                ..Default::default()
            },
            bounds,
        );
        assert!(mouse.up(&hud_release, bounds, false).is_none());
        assert!(mouse.dragging(Some(gpui::MouseButton::Middle)));
        assert!(
            mouse
                .up(
                    &gpui::MouseUpEvent {
                        button: gpui::MouseButton::Middle,
                        ..Default::default()
                    },
                    bounds,
                    false
                )
                .is_some()
        );
    }

    fn left_press(click_count: usize) -> gpui::MouseDownEvent {
        gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            click_count,
            ..Default::default()
        }
    }

    fn game_clicks(press: Press) -> Option<usize> {
        match press {
            Press::Game(ViewEvent::MouseDown { clicks, .. }) => Some(clicks),
            _ => None,
        }
    }

    #[test]
    fn double_clicking_a_tile_shows_it_single_and_keeps_both_presses_from_the_game() {
        let mut mouse = Mouse::default();
        let bounds = game_bounds();
        let release = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            ..Default::default()
        };
        assert_eq!(game_clicks(mouse.down(&left_press(1), bounds)), Some(1));
        assert_eq!(game_clicks(mouse.down(&left_press(2), bounds)), Some(2));
        mouse.up(&release, bounds, true);
        mouse.select_tile();
        assert!(matches!(
            mouse.down(&left_press(2), bounds),
            Press::ShowSingle
        ));
        assert!(mouse.up(&release, bounds, true).is_none());
        assert_eq!(game_clicks(mouse.down(&left_press(3), bounds)), Some(1));
    }

    #[test]
    fn a_press_after_selecting_a_tile_reaches_the_game_unless_it_completes_a_double_click() {
        let mut mouse = Mouse::default();
        let bounds = game_bounds();
        mouse.select_tile();
        assert_eq!(game_clicks(mouse.down(&left_press(1), bounds)), Some(1));
        assert_eq!(game_clicks(mouse.down(&left_press(2), bounds)), Some(2));
        mouse.select_tile();
        let right = gpui::MouseDownEvent {
            button: gpui::MouseButton::Right,
            click_count: 2,
            ..Default::default()
        };
        assert_eq!(game_clicks(mouse.down(&right, bounds)), Some(1));
        assert_eq!(game_clicks(mouse.down(&left_press(2), bounds)), Some(2));
    }

    #[test]
    fn a_press_that_closes_a_panel_keeps_its_release_from_the_game() {
        let mut mouse = Mouse::default();
        let bounds = game_bounds();
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            ..Default::default()
        };
        mouse.swallow(gpui::MouseButton::Left);
        assert!(mouse.up(&up, bounds, true).is_none());
        assert!(mouse.up(&up, bounds, true).is_some());
    }

    fn keystroke(key: &str, key_char: Option<&str>, modifiers: gpui::Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    #[test]
    fn shift_a_types_capital_a() {
        let shift = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            key(&keystroke("a", Some("A"), shift)),
            Some(Key {
                code: KeyCode::Char('A'),
                modifiers: Modifiers {
                    shift: true,
                    ..Default::default()
                }
            }),
        );
    }

    #[test]
    fn enter_is_a_named_key() {
        assert_eq!(
            key(&keystroke("enter", Some("\n"), gpui::Modifiers::default())).map(|k| k.code),
            Some(KeyCode::Named(NamedKey::Enter)),
        );
    }

    #[test]
    fn windows_keystrokes_reach_the_player_as_keys() {
        let none = gpui::Modifiers::default();
        let control = gpui::Modifiers {
            control: true,
            ..none
        };
        let alt_gr = gpui::Modifiers {
            alt: true,
            ..control
        };
        let windows_key = gpui::Modifiers {
            platform: true,
            ..none
        };
        let cases = [
            (
                keystroke("c", None, control),
                "Some(Key { code: Char('c'), modifiers: Modifiers { shift: false, control: true, alt: false, command: false } })",
            ),
            (
                keystroke("!", Some("!"), none),
                "Some(Key { code: Char('!'), modifiers: Modifiers { shift: false, control: false, alt: false, command: false } })",
            ),
            (
                keystroke("enter", None, none),
                "Some(Key { code: Named(Enter), modifiers: Modifiers { shift: false, control: false, alt: false, command: false } })",
            ),
            (
                keystroke("space", Some(" "), none),
                "Some(Key { code: Char(' '), modifiers: Modifiers { shift: false, control: false, alt: false, command: false } })",
            ),
            (
                keystroke("q", Some("@"), alt_gr),
                "Some(Key { code: Char('@'), modifiers: Modifiers { shift: false, control: true, alt: true, command: false } })",
            ),
            (
                keystroke("e", None, windows_key),
                "Some(Key { code: Char('e'), modifiers: Modifiers { shift: false, control: false, alt: false, command: true } })",
            ),
            (keystroke("menu", None, none), "None"),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(format!("{:?}", key(&keystroke)), expected, "{keystroke:?}");
        }
    }

    #[test]
    fn pressing_shift_is_a_shift_key_down() {
        let after = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            modifier_keys(gpui::Modifiers::default(), after),
            vec![ViewEvent::KeyDown(Key {
                code: KeyCode::Named(NamedKey::Shift),
                modifiers: Modifiers {
                    shift: true,
                    ..Default::default()
                },
            })],
        );
    }

    #[test]
    fn ime_offsets_convert_utf16_to_utf8_boundaries() {
        let offsets = [0, 1, 2, 3, 4, 5].map(|offset| utf16_to_byte("a😀é", offset));
        assert_eq!(offsets, [0, 1, 1, 5, 7, 7]);
    }
}
