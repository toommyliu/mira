use std::num::NonZeroU32;
use std::time::Duration;

pub use ruffle_core::events::{ImeEvent, MouseButton, NamedKey};
use ruffle_core::events::{MouseWheelDelta, TextControlCode};
use ruffle_core::{PlayerEvent, StageAlign, ViewportDimensions};

#[derive(Clone, Debug, PartialEq)]
pub enum ViewEvent {
    MouseMove(StagePoint),
    MouseDown {
        at: StagePoint,
        button: MouseButton,
        clicks: usize,
    },
    MouseUp {
        at: StagePoint,
        button: MouseButton,
    },
    MouseLeave,
    Wheel(MouseWheelDelta),
    KeyDown(Key),
    KeyUp(Key),
    Edit(Edit),
    Text(String),
    Ime(ImeEvent),
    Focus(bool),
    Visible(bool),
    Throttle(Option<Duration>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    width: NonZeroU32,
    height: NonZeroU32,
    scale: f64,
}

impl Viewport {
    pub fn new(logical_width: f32, logical_height: f32, scale: f32) -> Option<Viewport> {
        if !scale.is_finite()
            || scale <= 0.0
            || !logical_width.is_finite()
            || !logical_height.is_finite()
        {
            return None;
        }
        let width = NonZeroU32::new((logical_width * scale).round() as u32)?;
        let height = NonZeroU32::new((logical_height * scale).round() as u32)?;
        Some(Viewport {
            width,
            height,
            scale: scale.into(),
        })
    }

    pub(crate) fn width(self) -> u32 {
        self.width.get()
    }

    pub(crate) fn height(self) -> u32 {
        self.height.get()
    }

    pub(crate) fn scale(self) -> f64 {
        self.scale
    }

    pub(crate) fn between(self, from: Self, to: Self) -> bool {
        self.scale == from.scale
            && self.scale == to.scale
            && (from.width.min(to.width)..=from.width.max(to.width)).contains(&self.width)
            && (from.height.min(to.height)..=from.height.max(to.height)).contains(&self.height)
    }

    pub(crate) fn fitted(self, stage: Option<StageFit>) -> Self {
        let Some(stage) = stage else {
            return self;
        };
        let (width, height) = (stage.width.get() as f64, stage.height.get() as f64);
        let fit = (self.width() as f64 / width).min(self.height() as f64 / height);
        let extent = |n: f64| NonZeroU32::new((n * fit).round() as u32).unwrap_or(NonZeroU32::MIN);
        Self {
            width: extent(width),
            height: extent(height),
            scale: self.scale,
        }
    }

    pub(crate) fn dimensions(self) -> ViewportDimensions {
        ViewportDimensions {
            width: self.width(),
            height: self.height(),
            scale_factor: self.scale,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageFit {
    pub width: NonZeroU32,
    pub height: NonZeroU32,
    pub align: StageAlign,
}

// The slot is the space GPUI assigned. Only the fitted viewport is rendered.
// Keep both with the stage that produced the pixels through Metal completion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameLayout {
    pub(crate) slot: Viewport,
    pub(crate) viewport: Viewport,
    pub(crate) stage: Option<StageFit>,
}

impl FrameLayout {
    pub(crate) fn new(slot: Viewport, stage: Option<StageFit>) -> Self {
        Self {
            slot,
            viewport: slot.fitted(stage),
            stage,
        }
    }
}

// Fractions of the displayed stage. A queued resize can be superseded
// before the player processes input from that layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StagePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Named(NamedKey),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub command: bool,
}

#[derive(Debug)]
pub(crate) enum Effect {
    Event(PlayerEvent),
    MouseInStage(bool),
    Visible(bool),
    Throttle(Option<Duration>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Copy,
    Cut,
    Paste,
    SelectAll,
}

impl Edit {
    pub(crate) fn of(key: Key) -> Option<Edit> {
        match key.code {
            KeyCode::Char(c) if key.modifiers.command => Some(match c.to_ascii_lowercase() {
                'a' => Edit::SelectAll,
                'c' => Edit::Copy,
                'v' => Edit::Paste,
                'x' => Edit::Cut,
                _ => return None,
            }),
            _ => None,
        }
    }

    fn code(self) -> TextControlCode {
        match self {
            Edit::Copy => TextControlCode::Copy,
            Edit::Cut => TextControlCode::Cut,
            Edit::Paste => TextControlCode::Paste,
            Edit::SelectAll => TextControlCode::SelectAll,
        }
    }
}

pub(crate) fn translate(event: ViewEvent, viewport: Viewport, out: &mut Vec<Effect>) {
    use PlayerEvent as Event;
    let x = |at: StagePoint| at.x * f64::from(viewport.width());
    let y = |at: StagePoint| at.y * f64::from(viewport.height());
    let event = match event {
        ViewEvent::Visible(visible) => {
            out.push(Effect::Visible(visible));
            return;
        }
        ViewEvent::Throttle(throttle) => {
            out.push(Effect::Throttle(throttle));
            return;
        }
        ViewEvent::MouseMove(at) => {
            out.push(Effect::MouseInStage(true));
            Event::MouseMove { x: x(at), y: y(at) }
        }
        ViewEvent::MouseDown { at, button, clicks } => {
            out.push(Effect::MouseInStage(true));
            Event::MouseDown {
                x: x(at),
                y: y(at),
                button,
                index: Some(clicks.saturating_sub(1)),
            }
        }
        ViewEvent::MouseUp { at, button } => Event::MouseUp {
            x: x(at),
            y: y(at),
            button,
        },
        ViewEvent::MouseLeave => {
            out.push(Effect::MouseInStage(false));
            Event::MouseLeave
        }
        ViewEvent::Wheel(delta) => Event::MouseWheel { delta },
        ViewEvent::KeyDown(key) => {
            out.push(Effect::Event(Event::KeyDown {
                key: descriptor(key),
            }));
            if let Some(code) = text_control(key) {
                out.push(Effect::Event(Event::TextControl { code }));
            }
            return;
        }
        ViewEvent::KeyUp(key) => Event::KeyUp {
            key: descriptor(key),
        },
        ViewEvent::Edit(edit) => Event::TextControl { code: edit.code() },
        ViewEvent::Text(text) => {
            out.extend(
                text.chars()
                    .filter(|c| !c.is_control())
                    .map(|codepoint| Effect::Event(Event::TextInput { codepoint })),
            );
            return;
        }
        ViewEvent::Ime(event) => Event::Ime(event),
        ViewEvent::Focus(true) => Event::FocusGained,
        ViewEvent::Focus(false) => Event::FocusLost,
    };
    out.push(Effect::Event(event));
}

fn descriptor(key: Key) -> ruffle_core::events::KeyDescriptor {
    use ruffle_core::events::{KeyDescriptor, KeyLocation, LogicalKey, PhysicalKey};
    let (logical_key, physical_key) = match key.code {
        KeyCode::Char(c) => (LogicalKey::Character(c), physical_character(c)),
        KeyCode::Named(named) => {
            let physical = match named {
                NamedKey::Enter => PhysicalKey::Enter,
                NamedKey::Tab => PhysicalKey::Tab,
                NamedKey::Backspace => PhysicalKey::Backspace,
                NamedKey::Delete => PhysicalKey::Delete,
                NamedKey::Escape => PhysicalKey::Escape,
                NamedKey::Insert => PhysicalKey::Insert,
                NamedKey::Home => PhysicalKey::Home,
                NamedKey::End => PhysicalKey::End,
                NamedKey::PageUp => PhysicalKey::PageUp,
                NamedKey::PageDown => PhysicalKey::PageDown,
                NamedKey::ArrowLeft => PhysicalKey::ArrowLeft,
                NamedKey::ArrowRight => PhysicalKey::ArrowRight,
                NamedKey::ArrowUp => PhysicalKey::ArrowUp,
                NamedKey::ArrowDown => PhysicalKey::ArrowDown,
                NamedKey::Shift => PhysicalKey::ShiftLeft,
                NamedKey::Control => PhysicalKey::ControlLeft,
                NamedKey::Alt => PhysicalKey::AltLeft,
                NamedKey::Super => PhysicalKey::SuperLeft,
                NamedKey::F1 => PhysicalKey::F1,
                NamedKey::F2 => PhysicalKey::F2,
                NamedKey::F3 => PhysicalKey::F3,
                NamedKey::F4 => PhysicalKey::F4,
                NamedKey::F5 => PhysicalKey::F5,
                NamedKey::F6 => PhysicalKey::F6,
                NamedKey::F7 => PhysicalKey::F7,
                NamedKey::F8 => PhysicalKey::F8,
                NamedKey::F9 => PhysicalKey::F9,
                NamedKey::F10 => PhysicalKey::F10,
                NamedKey::F11 => PhysicalKey::F11,
                NamedKey::F12 => PhysicalKey::F12,
                NamedKey::F13 => PhysicalKey::F13,
                NamedKey::F14 => PhysicalKey::F14,
                NamedKey::F15 => PhysicalKey::F15,
                NamedKey::F16 => PhysicalKey::F16,
                NamedKey::F17 => PhysicalKey::F17,
                NamedKey::F18 => PhysicalKey::F18,
                NamedKey::F19 => PhysicalKey::F19,
                NamedKey::F20 => PhysicalKey::F20,
                NamedKey::F21 => PhysicalKey::F21,
                NamedKey::F22 => PhysicalKey::F22,
                NamedKey::F23 => PhysicalKey::F23,
                NamedKey::F24 => PhysicalKey::F24,
                _ => PhysicalKey::Unknown,
            };
            (LogicalKey::Named(named), physical)
        }
    };
    KeyDescriptor {
        physical_key,
        logical_key,
        key_location: KeyLocation::Standard,
    }
}

fn physical_character(c: char) -> ruffle_core::events::PhysicalKey {
    use ruffle_core::events::PhysicalKey as P;
    match c.to_ascii_lowercase() {
        'a' => P::KeyA,
        'b' => P::KeyB,
        'c' => P::KeyC,
        'd' => P::KeyD,
        'e' => P::KeyE,
        'f' => P::KeyF,
        'g' => P::KeyG,
        'h' => P::KeyH,
        'i' => P::KeyI,
        'j' => P::KeyJ,
        'k' => P::KeyK,
        'l' => P::KeyL,
        'm' => P::KeyM,
        'n' => P::KeyN,
        'o' => P::KeyO,
        'p' => P::KeyP,
        'q' => P::KeyQ,
        'r' => P::KeyR,
        's' => P::KeyS,
        't' => P::KeyT,
        'u' => P::KeyU,
        'v' => P::KeyV,
        'w' => P::KeyW,
        'x' => P::KeyX,
        'y' => P::KeyY,
        'z' => P::KeyZ,
        '0' | ')' => P::Digit0,
        '1' | '!' => P::Digit1,
        '2' | '@' => P::Digit2,
        '3' | '#' => P::Digit3,
        '4' | '$' => P::Digit4,
        '5' | '%' => P::Digit5,
        '6' | '^' => P::Digit6,
        '7' | '&' => P::Digit7,
        '8' | '*' => P::Digit8,
        '9' | '(' => P::Digit9,
        '`' | '~' => P::Backquote,
        '-' | '_' => P::Minus,
        '=' | '+' => P::Equal,
        '[' | '{' => P::BracketLeft,
        ']' | '}' => P::BracketRight,
        '\\' | '|' => P::Backslash,
        ';' | ':' => P::Semicolon,
        '\'' | '"' => P::Quote,
        ',' | '<' => P::Comma,
        '.' | '>' => P::Period,
        '/' | '?' => P::Slash,
        ' ' => P::Space,
        _ => P::Unknown,
    }
}

fn text_control(key: Key) -> Option<TextControlCode> {
    use NamedKey as N;
    use TextControlCode as T;
    let m = key.modifiers;
    if let Some(edit) = Edit::of(key) {
        return Some(edit.code());
    }
    Some(match key.code {
        KeyCode::Named(N::Enter) => T::Enter,
        KeyCode::Named(N::Backspace) if m.alt => T::BackspaceWord,
        KeyCode::Named(N::Backspace) => T::Backspace,
        KeyCode::Named(N::Delete) if m.alt => T::DeleteWord,
        KeyCode::Named(N::Delete) => T::Delete,
        KeyCode::Named(N::ArrowLeft) => match (m.shift, m.alt, m.command) {
            (true, _, true) => T::SelectLeftLine,
            (false, _, true) => T::MoveLeftLine,
            (true, true, _) => T::SelectLeftWord,
            (false, true, _) => T::MoveLeftWord,
            (true, false, _) => T::SelectLeft,
            (false, false, _) => T::MoveLeft,
        },
        KeyCode::Named(N::ArrowRight) => match (m.shift, m.alt, m.command) {
            (true, _, true) => T::SelectRightLine,
            (false, _, true) => T::MoveRightLine,
            (true, true, _) => T::SelectRightWord,
            (false, true, _) => T::MoveRightWord,
            (true, false, _) => T::SelectRight,
            (false, false, _) => T::MoveRight,
        },
        KeyCode::Named(N::Home) => match (m.shift, m.command) {
            (true, true) => T::SelectLeftDocument,
            (false, true) => T::MoveLeftDocument,
            (true, false) => T::SelectLeftLine,
            (false, false) => T::MoveLeftLine,
        },
        KeyCode::Named(N::End) => match (m.shift, m.command) {
            (true, true) => T::SelectRightDocument,
            (false, true) => T::MoveRightDocument,
            (true, false) => T::SelectRightLine,
            (false, false) => T::MoveRightLine,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(player: &mut ruffle_core::Player, event: ViewEvent) {
        let mut effects = Vec::new();
        translate(
            event,
            Viewport::new(100.0, 100.0, 1.0).unwrap(),
            &mut effects,
        );
        for effect in effects {
            if let Effect::Event(event) = effect {
                player.handle_event(event);
            }
        }
    }

    #[test]
    fn releasing_a_movement_shortcut_does_not_leave_modifiers_held() {
        use ruffle_core::events::KeyCode as FlashKey;

        for modifier in [NamedKey::Control, NamedKey::Alt] {
            let player = ruffle_core::PlayerBuilder::new().build();
            let mut player = player.lock().unwrap();
            let key = |code| Key {
                code,
                modifiers: Modifiers::default(),
            };
            for event in [
                ViewEvent::KeyDown(key(KeyCode::Named(modifier))),
                ViewEvent::KeyDown(key(KeyCode::Char('w'))),
                ViewEvent::KeyUp(key(KeyCode::Char('w'))),
                ViewEvent::KeyUp(key(KeyCode::Named(modifier))),
                ViewEvent::KeyDown(key(KeyCode::Char('w'))),
            ] {
                send(&mut player, event);
            }
            assert_eq!(
                player.mutate_with_update_context(|context| (
                    context.input.is_key_down(FlashKey::CONTROL),
                    context.input.is_key_down(FlashKey::ALT),
                    context.input.is_key_down(FlashKey::W),
                )),
                (false, false, true),
                "{modifier:?}",
            );
        }
    }

    #[test]
    fn overlapping_movement_keys_release_independently() {
        use ruffle_core::events::KeyCode as FlashKey;

        let player = ruffle_core::PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        let key = |c| Key {
            code: KeyCode::Char(c),
            modifiers: Modifiers::default(),
        };
        for (event, expected) in [
            (ViewEvent::KeyDown(key('w')), (true, false)),
            (ViewEvent::KeyDown(key('d')), (true, true)),
            (ViewEvent::KeyUp(key('w')), (false, true)),
            (ViewEvent::KeyUp(key('d')), (false, false)),
            (ViewEvent::KeyDown(key('W')), (true, false)),
            (ViewEvent::KeyUp(key('w')), (false, false)),
        ] {
            send(&mut player, event);
            assert_eq!(
                player.mutate_with_update_context(|context| (
                    context.input.is_key_down(FlashKey::W),
                    context.input.is_key_down(FlashKey::D),
                )),
                expected,
            );
        }
    }

    #[test]
    fn view_events_translate_to_literal_player_effects() {
        let cases = [
            (
                ViewEvent::MouseDown {
                    at: StagePoint { x: 0.25, y: 0.5 },
                    button: MouseButton::Left,
                    clicks: 2,
                },
                "[MouseInStage(true), Event(MouseDown { x: 512.0, y: 740.0, button: Left, index: Some(1) })]",
            ),
            (
                ViewEvent::MouseLeave,
                "[MouseInStage(false), Event(MouseLeave)]",
            ),
            (
                ViewEvent::KeyDown(Key {
                    code: KeyCode::Named(NamedKey::Backspace),
                    modifiers: Modifiers::default(),
                }),
                "[Event(KeyDown { key: KeyDescriptor { physical_key: Backspace, logical_key: Named(Backspace), key_location: Standard } }), Event(TextControl { code: Backspace })]",
            ),
            (
                ViewEvent::Text("é\n".into()),
                "[Event(TextInput { codepoint: 'é' })]",
            ),
            (
                ViewEvent::Edit(Edit::Paste),
                "[Event(TextControl { code: Paste })]",
            ),
            (ViewEvent::Focus(false), "[Event(FocusLost)]"),
            (ViewEvent::Visible(false), "[Visible(false)]"),
        ];
        for (event, expected) in cases {
            let mut effects = Vec::new();
            translate(
                event,
                Viewport::new(1024.0, 740.0, 2.0).unwrap(),
                &mut effects,
            );
            assert_eq!(format!("{effects:?}"), expected);
        }
    }

    #[test]
    fn command_c_is_a_key_and_copy() {
        let mut effects = Vec::new();
        translate(
            ViewEvent::KeyDown(Key {
                code: KeyCode::Char('c'),
                modifiers: Modifiers {
                    command: true,
                    ..Default::default()
                },
            }),
            Viewport::new(1024.0, 740.0, 2.0).unwrap(),
            &mut effects,
        );
        assert_eq!(
            format!("{effects:?}"),
            "[Event(KeyDown { key: KeyDescriptor { physical_key: KeyC, logical_key: Character('c'), key_location: Standard } }), Event(TextControl { code: Copy })]"
        );
    }

    #[test]
    fn viewport_validates_and_scales_logical_dimensions() {
        assert_eq!(
            Viewport::new(1024.0, 740.0, 2.0).map(|v| (v.width(), v.height(), v.scale())),
            Some((2048, 1480, 2.0))
        );
        for (width, height, scale) in [
            (0.0, 740.0, 2.0),
            (-1.0, 10.0, 1.0),
            (10.0, 0.0, 1.0),
            (10.0, 10.0, f32::NAN),
            (10.0, 10.0, 0.0),
        ] {
            assert_eq!(Viewport::new(width, height, scale), None);
        }
    }
}
