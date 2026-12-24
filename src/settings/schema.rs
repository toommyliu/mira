use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(Clone))]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    pub(crate) start: Start,
    pub(crate) quit_shortcut: QuitShortcut,
    pub(crate) skip_close_confirmation: bool,
    pub(crate) hide_sidebar: bool,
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
    pub(crate) hidden_recent_scripts: Vec<PathBuf>,
    pub(crate) start_replacements: bool,
    pub(crate) collapsed_sources: CollapsedSources,
    pub(crate) player: Player,
    pub(crate) remote_access: bool,
    pub(crate) tailscale: bool,
    pub(crate) extras: Extras,
    #[serde(with = "shortcuts")]
    pub(crate) shortcuts: Overrides,
}
