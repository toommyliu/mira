mod schema;
mod shortcuts;
#[cfg(test)]
mod tests;
pub(crate) mod theme;

use std::{
    io,
    path::{Path, PathBuf},
};

use gpui::{App, Global, Hsla, Window};
use mira_ui::ColorToken;

use crate::data_file;
pub(crate) use schema::{
    Channel, CollapsedSources, Extras, Player, QuitShortcut, Settings, Start, TabFact, TabHeight,
    TabLine, TabRows,
};
pub(crate) use shortcuts::{Overrides, Shortcut, Taken, assign as assign_shortcut};
use theme::{Appearance, MonoSize, TextSize, Variant};

#[cfg(test)]
impl Settings {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        Ok(data_file::read_json(path)?.unwrap_or_default())
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        data_file::write_json(path, self)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChangeImpact {
    pub(crate) theme: bool,
    pub(crate) font_smoothing: bool,
    pub(crate) appearance: bool,
    pub(crate) shortcuts: bool,
    pub(crate) clients: bool,
    pub(crate) settings_window: bool,
}

impl ChangeImpact {
    const NONE: Self = Self {
        theme: false,
        font_smoothing: false,
        appearance: false,
        shortcuts: false,
        clients: false,
        settings_window: false,
    };
    const THEME: Self = Self {
        theme: true,
        ..Self::NONE
    };
    const APPEARANCE: Self = Self {
        appearance: true,
        ..Self::THEME
    };
    const SMOOTHING: Self = Self {
        font_smoothing: true,
        ..Self::NONE
    };
    const SHORTCUTS: Self = Self {
        shortcuts: true,
        ..Self::NONE
    };
    const CLIENTS: Self = Self {
        clients: true,
        ..Self::NONE
    };
    const SETTINGS_WINDOW: Self = Self {
        settings_window: true,
        ..Self::NONE
    };

    fn any(self) -> bool {
        self.theme
            || self.font_smoothing
            || self.appearance
            || self.shortcuts
            || self.clients
            || self.settings_window
    }

    fn apply(self, cx: &mut App) {
        if self.appearance {
            cx.set_window_appearance(get(cx).appearance.window_override());
        }
        #[cfg(not(test))]
        if self.font_smoothing {
            mira_platform::set_font_smoothing(get(cx).font_smoothing);
        }
        if self.theme {
            let settings = get(cx);
            cx.set_global(settings.theme(settings.variant(cx.window_appearance())));
        }
        if self.theme || self.font_smoothing || self.shortcuts {
            cx.refresh_windows();
        }
    }
}

pub(crate) struct PreferencesStore {
    path: PathBuf,
    settings: Settings,
    pending: bool,
    needs_backup: bool,
    on_change: fn(ChangeImpact, &mut App),
}

impl Global for PreferencesStore {}

impl PreferencesStore {
    fn open(path: PathBuf, on_change: fn(ChangeImpact, &mut App)) -> Self {
        let (settings, needs_backup) = match data_file::read_json(&path) {
            Ok(value) => (value.unwrap_or_default(), false),
            Err(error) => {
                data_file::set_aside(&path, &error);
                (Settings::default(), !matches!(path.try_exists(), Ok(false)))
            }
        };
        let mut store = Self {
            path,
            settings,
            pending: !needs_backup,
            needs_backup,
            on_change,
        };
        store.save();
        store
    }

    fn save(&mut self) {
        if self.pending {
            if let Err(error) = self.write() {
                tracing::warn!(%error, path = %self.path.display(), "couldn't save settings");
            } else {
                self.pending = false;
            }
        }
    }

    fn write(&mut self) -> io::Result<()> {
        if self.needs_backup {
            if self.path.try_exists()? {
                data_file::move_aside(&self.path)?;
            }
            self.needs_backup = false;
        }
        data_file::write_json(&self.path, &self.settings)
    }
}

#[cfg(test)]
pub(crate) fn init(path: PathBuf, cx: &mut App) {
    load(path, |_, _| {}, cx);
}

#[cfg(test)]
pub(crate) fn preview(path: PathBuf, settings: Settings, cx: &mut App) {
    cx.set_global(PreferencesStore {
        path,
        settings,
        pending: false,
        needs_backup: false,
        on_change: |_, _| {},
    });
}

pub(crate) fn load(path: PathBuf, on_change: fn(ChangeImpact, &mut App), cx: &mut App) {
    cx.set_global(PreferencesStore::open(path, on_change));
    ChangeImpact {
        font_smoothing: true,
        ..ChangeImpact::APPEARANCE
    }
    .apply(cx);
}

pub(crate) fn get(cx: &App) -> &Settings {
    &cx.global::<PreferencesStore>().settings
}

pub(crate) fn follow_system(window: &mut Window) {
    window
        .observe_window_appearance(|_, cx| {
            if get(cx).appearance == Appearance::System {
                ChangeImpact::THEME.apply(cx);
            }
        })
        .detach();
}

fn persist(cx: &mut App, edit: impl FnOnce(&mut Settings) -> bool) -> bool {
    let store = cx.global_mut::<PreferencesStore>();
    let changed = edit(&mut store.settings);
    store.pending |= changed;
    store.save();
    changed
}

fn change(cx: &mut App, impact: ChangeImpact, edit: impl FnOnce(&mut Settings) -> bool) -> bool {
    let changed = persist(cx, edit);
    if changed {
        impact.apply(cx);
        (cx.global::<PreferencesStore>().on_change)(impact, cx);
    }
    changed
}

fn replace<T: PartialEq>(field: &mut T, value: T) -> bool {
    if *field == value {
        return false;
    }
    *field = value;
    true
}

pub(crate) fn set_start(value: Start, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.start, value)
    });
}

pub(crate) fn set_quit_shortcut(value: QuitShortcut, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.quit_shortcut, value)
    });
}

pub(crate) fn set_check_updates(on: bool, cx: &mut App) -> bool {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.skip_update_checks, !on)
    })
}

pub(crate) fn set_update_channel(value: Channel, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.update_channel, Some(value))
    });
}

pub(crate) fn set_separate_aqw_settings(value: bool, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.separate_aqw_settings, value)
    });
}

pub(crate) fn set_remote_access(on: bool, cx: &mut App) -> bool {
    persist(cx, |s| replace(&mut s.remote_access, on))
}

pub(crate) fn set_tailscale(on: bool, cx: &mut App) -> bool {
    persist(cx, |s| replace(&mut s.tailscale, on))
}

pub(crate) fn set_appearance(value: Appearance, cx: &mut App) {
    change(cx, ChangeImpact::APPEARANCE, |s| {
        replace(&mut s.appearance, value)
    });
}

pub(crate) fn set_pointer_cursors(value: bool, cx: &mut App) {
    change(cx, ChangeImpact::THEME, |s| {
        replace(&mut s.pointer_cursors, value)
    });
}

pub(crate) fn set_font_smoothing(value: bool, cx: &mut App) {
    change(cx, ChangeImpact::SMOOTHING, |s| {
        replace(&mut s.font_smoothing, value)
    });
}

pub(crate) fn set_font(value: Option<String>, cx: &mut App) {
    change(cx, ChangeImpact::THEME, |s| replace(&mut s.font, value));
}

pub(crate) fn set_mono_font(value: Option<String>, cx: &mut App) {
    change(cx, ChangeImpact::THEME, |s| {
        replace(&mut s.mono_font, value)
    });
}

pub(crate) fn set_text_size(value: TextSize, cx: &mut App) {
    change(cx, ChangeImpact::THEME, |s| {
        replace(&mut s.text_size, value)
    });
}

pub(crate) fn set_mono_size(value: MonoSize, cx: &mut App) {
    change(cx, ChangeImpact::THEME, |s| {
        replace(&mut s.mono_size, value)
    });
}

pub(crate) fn set_shortcuts(value: Overrides, cx: &mut App) {
    change(cx, ChangeImpact::SHORTCUTS, |s| {
        replace(&mut s.shortcuts, value)
    });
}

pub(crate) fn set_color(variant: Variant, token: ColorToken, color: Option<Hsla>, cx: &mut App) {
    let impact = if get(cx).variant(cx.window_appearance()) == variant {
        ChangeImpact::THEME
    } else {
        ChangeImpact::SETTINGS_WINDOW
    };
    change(cx, impact, |s| {
        let before = s.colors.of(variant).get(&token).copied();
        if let Some(color) = color {
            s.set_color(variant, token, color);
        } else {
            s.colors.of_mut(variant).remove(&token);
        }
        before.as_ref() != s.colors.of(variant).get(&token)
    });
}

impl Settings {
    fn reset_appearance_fields(&mut self, active: Variant) -> ChangeImpact {
        let appearance = replace(&mut self.appearance, Appearance::default());
        let active_colors = replace(self.colors.of_mut(active), Default::default());
        let other_colors = replace(self.colors.of_mut(active.other()), Default::default());
        let theme = appearance
            | replace(&mut self.pointer_cursors, false)
            | replace(&mut self.font, None)
            | replace(&mut self.mono_font, None)
            | replace(&mut self.text_size, TextSize::default())
            | replace(&mut self.mono_size, MonoSize::default())
            | active_colors;
        let font_smoothing = replace(&mut self.font_smoothing, false);
        ChangeImpact {
            theme,
            font_smoothing,
            appearance,
            settings_window: other_colors && !theme && !font_smoothing,
            ..ChangeImpact::NONE
        }
    }

    pub(crate) fn appearance_changed(&self) -> bool {
        self.appearance != Appearance::default()
            || self.pointer_cursors
            || self.font_smoothing
            || self.font.is_some()
            || self.mono_font.is_some()
            || self.text_size != TextSize::default()
            || self.mono_size != MonoSize::default()
            || self.colors != theme::Colors::default()
    }
}

pub(crate) fn reset_appearance(cx: &mut App) {
    let active = get(cx).variant(cx.window_appearance());
    let mut impact = ChangeImpact::default();
    if persist(cx, |s| {
        impact = s.reset_appearance_fields(active);
        impact.any()
    }) {
        impact.apply(cx);
        (cx.global::<PreferencesStore>().on_change)(impact, cx);
    }
}

pub(crate) fn start(cx: &App) -> Start {
    get(cx).start
}

pub(crate) fn quit_shortcut(cx: &App) -> QuitShortcut {
    get(cx).quit_shortcut
}

pub(crate) fn confirm_close(cx: &App) -> bool {
    !get(cx).skip_close_confirmation
}

pub(crate) fn set_confirm_close(on: bool, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.skip_close_confirmation, !on)
    });
}

pub(crate) fn check_updates(cx: &App) -> bool {
    !get(cx).skip_update_checks
}

pub(crate) fn separate_aqw_settings(cx: &App) -> bool {
    get(cx).separate_aqw_settings
}

pub(crate) fn sidebar(cx: &App) -> bool {
    !get(cx).hide_sidebar
}

pub(crate) fn set_sidebar(open: bool, cx: &mut App) {
    persist(cx, |s| replace(&mut s.hide_sidebar, !open));
}

pub(crate) fn tab_rows(cx: &App) -> TabRows {
    get(cx).tab_rows
}

pub(crate) fn set_tab_rows(rows: TabRows, cx: &mut App) {
    change(cx, ChangeImpact::CLIENTS, |s| {
        replace(&mut s.tab_rows, rows)
    });
}

pub(crate) fn tab_height(cx: &App) -> TabHeight {
    get(cx).tab_height
}

pub(crate) fn set_tab_height(height: TabHeight, cx: &mut App) {
    change(cx, ChangeImpact::CLIENTS, |s| {
        replace(&mut s.tab_height, height)
    });
}

pub(crate) fn reset_tab_layout(cx: &mut App) {
    change(cx, ChangeImpact::CLIENTS, |s| {
        replace(&mut s.tab_rows, TabRows::default())
            | replace(&mut s.tab_height, TabHeight::default())
    });
}

pub(crate) fn start_replacements(cx: &App) -> bool {
    get(cx).start_replacements
}

pub(crate) fn set_start_replacements(on: bool, cx: &mut App) {
    persist(cx, |s| replace(&mut s.start_replacements, on));
}

pub(crate) fn collapsed_sources(cx: &App) -> CollapsedSources {
    get(cx).collapsed_sources
}

pub(crate) fn collapse_sources(cx: &mut App, edit: impl FnOnce(&mut CollapsedSources)) {
    persist(cx, |s| {
        let before = s.collapsed_sources;
        edit(&mut s.collapsed_sources);
        before != s.collapsed_sources
    });
}

pub(crate) fn player(cx: &App) -> Player {
    get(cx).player
}

pub(crate) fn change_player(cx: &mut App, edit: impl FnOnce(&mut Player)) {
    persist(cx, |s| {
        let before = s.player;
        edit(&mut s.player);
        before != s.player
    });
}

pub(crate) fn remote_access(cx: &App) -> bool {
    get(cx).remote_access
}

pub(crate) fn tailscale(cx: &App) -> bool {
    get(cx).tailscale
}

pub(crate) fn extras(cx: &App) -> Extras {
    get(cx).extras
}

pub(crate) fn set_extras(extras: Extras, cx: &mut App) {
    persist(cx, |s| replace(&mut s.extras, extras));
}

pub(crate) fn script_folders(cx: &App) -> &[PathBuf] {
    &get(cx).script_folders
}

fn add(paths: &mut Vec<PathBuf>, path: PathBuf) -> bool {
    if paths.contains(&path) {
        return false;
    }
    paths.push(path);
    true
}

fn remove(paths: &mut Vec<PathBuf>, path: &Path) -> bool {
    let before = paths.len();
    paths.retain(|kept| kept != path);
    paths.len() != before
}

pub(crate) fn add_script_folder(folder: PathBuf, cx: &mut App) {
    persist(cx, |s| add(&mut s.script_folders, folder));
}

pub(crate) fn replace_script_folder(old: &Path, new: PathBuf, cx: &mut App) {
    if old == new {
        return;
    }
    persist(cx, |s| {
        let folders = &mut s.script_folders;
        if folders.contains(&new) {
            return remove(folders, old);
        }
        let Some(slot) = folders.iter_mut().find(|kept| *kept == old) else {
            return false;
        };
        *slot = new;
        true
    });
}

pub(crate) fn remove_script_folder(folder: &Path, cx: &mut App) {
    persist(cx, |s| remove(&mut s.script_folders, folder));
}

pub(crate) fn hidden_recent_scripts(cx: &App) -> &[PathBuf] {
    &get(cx).hidden_recent_scripts
}

pub(crate) fn hide_recent_script(script: PathBuf, cx: &mut App) {
    persist(cx, |s| add(&mut s.hidden_recent_scripts, script));
}

pub(crate) fn show_recent_script(script: &Path, cx: &mut App) {
    persist(cx, |s| remove(&mut s.hidden_recent_scripts, script));
}

pub(crate) fn shop_warning(cx: &App) -> bool {
    !get(cx).skip_shop_warning
}

pub(crate) fn set_shop_warning(on: bool, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.skip_shop_warning, !on)
    });
}

pub(crate) fn shortcuts(cx: &App) -> &Overrides {
    &get(cx).shortcuts
}
