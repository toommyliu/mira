use std::path::PathBuf;

use gpui::{Pixels, px};
use serde::{Deserialize, Deserializer, Serialize};

use super::{
    Overrides, shortcuts,
    theme::{Appearance, Colors, MonoSize, TextSize},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Channel {
    #[default]
    Stable,
    Nightly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Extras {
    pub(crate) copy_menus: bool,
    pub(crate) chat_recall: bool,
    pub(crate) bank_search: bool,
    pub(crate) percentages: bool,
    pub(crate) hide_music_button: bool,
    pub(crate) damage_text: bool,
    pub(crate) aura_text: bool,
    pub(crate) timers: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Start {
    #[default]
    Client,
    Manager,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum QuitShortcut {
    Direct,
    #[default]
    Hold,
    DoublePress,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CollapsedSources {
    pub(crate) folders: bool,
    pub(crate) packages: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Player {
    pub(crate) smooth_motion: bool,
    pub(crate) performance_stats: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct SidebarWidth(Pixels);

impl SidebarWidth {
    pub(crate) const MIN: Pixels = px(176.0);
    pub(crate) const MAX: Pixels = px(400.0);

    pub(crate) fn new(width: Pixels) -> Self {
        Self(width.round().clamp(Self::MIN, Self::MAX))
    }

    pub(crate) fn pixels(self) -> Pixels {
        self.0
    }
}

impl Default for SidebarWidth {
    fn default() -> Self {
        Self::new(mira_ui::theme::Layout::default().sidebar)
    }
}

impl<'de> Deserialize<'de> for SidebarWidth {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Pixels::deserialize(deserializer).map(Self::new)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    pub(crate) start: Start,
    pub(crate) restart_scripts_at_launch: bool,
    pub(crate) quit_shortcut: QuitShortcut,
    pub(crate) skip_close_confirmation: bool,
    pub(crate) hide_sidebar: bool,
    pub(crate) sidebar_width: SidebarWidth,
    pub(crate) hide_manager_sidebar: bool,
    pub(crate) appearance: Appearance,
    pub(crate) pointer_cursors: bool,
    pub(crate) font_smoothing: bool,
    pub(crate) font: Option<String>,
    pub(crate) mono_font: Option<String>,
    pub(crate) text_size: TextSize,
    pub(crate) mono_size: MonoSize,
    pub(crate) colors: Colors,
    pub(crate) script_folders: Vec<PathBuf>,
    pub(crate) skip_shop_warning: bool,
    pub(crate) skip_update_checks: bool,
    pub(crate) update_channel: Option<Channel>,
    pub(crate) separate_aqw_settings: bool,
    #[serde(rename = "headlessTabs")]
    pub(crate) lite_tabs: bool,
    pub(crate) start_replacements: bool,
    pub(crate) collapsed_sources: CollapsedSources,
    pub(crate) player: Player,
    pub(crate) remote_access: bool,
    pub(crate) tailscale: bool,
    pub(crate) extras: Extras,
    pub(crate) redact: bool,
    #[serde(with = "shortcuts")]
    pub(crate) shortcuts: Overrides,
}
