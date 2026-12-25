use std::collections::BTreeMap;

use gpui::{Hsla, WindowAppearance, px};
use mira_ui::{
    ColorToken, Theme,
    theme::{Typography, parse_hex, to_hex},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::Settings;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub(super) fn window_override(self) -> Option<WindowAppearance> {
        match self {
            Self::System => None,
            Self::Light => Some(WindowAppearance::Light),
            Self::Dark => Some(WindowAppearance::Dark),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    Light,
    Dark,
}

impl Variant {
    pub(super) fn other(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hex(pub(crate) Hsla);

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&to_hex(self.0))
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_hex(&text)
            .map(Hex)
            .ok_or_else(|| serde::de::Error::custom(format!("{text} isn't a #RRGGBB color")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct FontSize<const MIN: u8, const MAX: u8, const DEFAULT: u8>(pub(crate) u8);

pub(crate) type TextSize = FontSize<11, 16, 13>;
pub(crate) type MonoSize = FontSize<9, 14, 11>;

impl<const MIN: u8, const MAX: u8, const DEFAULT: u8> FontSize<MIN, MAX, DEFAULT> {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        text.trim()
            .parse::<u8>()
            .ok()
            .filter(|size| (MIN..=MAX).contains(size))
            .map(Self)
    }

    fn pixels(self) -> gpui::Pixels {
        px(f32::from(self.0))
    }
}

impl<const MIN: u8, const MAX: u8, const DEFAULT: u8> Default for FontSize<MIN, MAX, DEFAULT> {
    fn default() -> Self {
        Self(DEFAULT)
    }
}

impl<'de, const MIN: u8, const MAX: u8, const DEFAULT: u8> Deserialize<'de>
    for FontSize<MIN, MAX, DEFAULT>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let size = f64::deserialize(deserializer)?;
        Ok(Self(
            size.clamp(f64::from(MIN), f64::from(MAX)).round() as u8
        ))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Colors {
    pub(crate) light: BTreeMap<ColorToken, Hex>,
    pub(crate) dark: BTreeMap<ColorToken, Hex>,
}

impl Colors {
    pub(crate) fn of(&self, variant: Variant) -> &BTreeMap<ColorToken, Hex> {
        match variant {
            Variant::Light => &self.light,
            Variant::Dark => &self.dark,
        }
    }

    pub(super) fn of_mut(&mut self, variant: Variant) -> &mut BTreeMap<ColorToken, Hex> {
        match variant {
            Variant::Light => &mut self.light,
            Variant::Dark => &mut self.dark,
        }
    }
}

impl Settings {
    pub(crate) fn theme(&self, variant: Variant) -> Theme {
        let colors: Vec<_> = self
            .colors
            .of(variant)
            .iter()
            .map(|(&token, &Hex(color))| (token, color))
            .collect();
        let mut theme = Theme::customized(variant == Variant::Dark, &colors);
        theme.pointer_cursor = self.pointer_cursors;
        if let Some(font) = &self.font {
            theme.font_family = font.clone().into();
        }
        if let Some(font) = &self.mono_font {
            theme.mono_family = font.clone().into();
        }
        theme.typography = Typography {
            mono: self.mono_size.pixels(),
            ..Typography::sized(f32::from(self.text_size.0))
        };
        theme
    }

    pub(super) fn variant(&self, window: WindowAppearance) -> Variant {
        match self.appearance.window_override().unwrap_or(window) {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Variant::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Variant::Dark,
        }
    }

    pub(super) fn set_color(&mut self, variant: Variant, token: ColorToken, color: Hsla) {
        self.colors.of_mut(variant).remove(&token);
        if to_hex(self.theme(variant).color(token)) != to_hex(color) {
            self.colors.of_mut(variant).insert(token, Hex(color));
        }
    }
}
