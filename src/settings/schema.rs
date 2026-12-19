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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TabLine {
    Name,
    Second,
    Third,
    Hidden,
}

impl TabLine {
    pub(crate) const ALL: [Self; 4] = [Self::Name, Self::Second, Self::Third, Self::Hidden];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Name => "Name line",
            Self::Second => "Second line",
            Self::Third => "Third line",
            Self::Hidden => "Hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TabHeight {
    #[default]
    Fit,
    Same,
}

impl TabHeight {
    pub(crate) const ALL: [Self; 2] = [Self::Fit, Self::Same];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit each tab",
            Self::Same => "Same height",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TabFact {
    Status,
    Script,
    Time,
    Server,
    Queue,
    Activity,
}

impl TabFact {
    pub(crate) const ALL: [Self; 6] = [
        Self::Status,
        Self::Script,
        Self::Time,
        Self::Server,
        Self::Queue,
        Self::Activity,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Script => "Script",
            Self::Time => "Time",
            Self::Server => "Server",
            Self::Queue => "Queue",
            Self::Activity => "Activity",
        }
    }

    pub(crate) fn fits(self, line: TabLine) -> bool {
        line != TabLine::Name || matches!(self, Self::Status | Self::Time)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<(TabFact, TabLine)>")]
pub(crate) struct TabRows([(TabFact, TabLine); TabFact::ALL.len()]);

impl Default for TabRows {
    fn default() -> Self {
        Self([
            (TabFact::Status, TabLine::Name),
            (TabFact::Script, TabLine::Second),
            (TabFact::Time, TabLine::Second),
            (TabFact::Activity, TabLine::Third),
            (TabFact::Server, TabLine::Hidden),
            (TabFact::Queue, TabLine::Hidden),
        ])
    }
}

impl From<Vec<(TabFact, TabLine)>> for TabRows {
    fn from(stored: Vec<(TabFact, TabLine)>) -> Self {
        let Self(defaults) = Self::default();
        let has_activity = stored.iter().any(|(fact, _)| *fact == TabFact::Activity);
        let mut placed: Vec<(TabFact, TabLine)> = Vec::with_capacity(defaults.len());
        for (fact, line) in stored.into_iter().chain(defaults) {
            if fact.fits(line) && placed.iter().all(|(other, _)| *other != fact) {
                placed.push((fact, line));
            }
        }
        placed.sort_by_key(|(_, line)| *line);
        let rows = Self(std::array::from_fn(|at| placed[at]));
        if !has_activity && rows != Self::default() {
            return rows.without_activity();
        }
        rows
    }
}

impl TabRows {
    pub(crate) fn on(self, line: TabLine) -> impl Iterator<Item = TabFact> {
        self.0
            .into_iter()
            .filter(move |(_, at)| *at == line)
            .map(|(fact, _)| fact)
    }

    pub(crate) fn without_activity(mut self) -> Self {
        for (fact, line) in &mut self.0 {
            if *fact == TabFact::Activity {
                *line = TabLine::Hidden;
            }
        }
        self
    }

    pub(crate) fn below_name(self) -> impl Iterator<Item = TabLine> {
        [TabLine::Second, TabLine::Third]
            .into_iter()
            .filter(move |line| self.on(*line).next().is_some())
    }

    pub(crate) fn moved(self, fact: TabFact, line: TabLine, index: usize) -> Self {
        if !fact.fits(line) {
            return self;
        }
        let mut placed: Vec<_> = self
            .0
            .into_iter()
            .filter(|(other, _)| *other != fact)
            .collect();
        let at = placed
            .iter()
            .enumerate()
            .filter(|(_, (_, at))| *at == line)
            .map(|(at, _)| at)
            .nth(index)
            .unwrap_or(placed.len());
        placed.insert(at, (fact, line));
        placed.sort_by_key(|(_, line)| *line);
        Self(std::array::from_fn(|at| placed[at]))
    }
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
    #[serde(rename = "tabLayout", alias = "tabRows")]
    pub(crate) tab_rows: TabRows,
    pub(crate) tab_height: TabHeight,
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
