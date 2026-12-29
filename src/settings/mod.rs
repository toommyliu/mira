pub(crate) mod save;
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
use save::{Queue, SaveState, Writer};
pub(crate) use schema::{
    Channel, CollapsedSources, Extras, Player, QuitShortcut, Settings, SidebarWidth, Start,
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
    pub(crate) settings_window: bool,
    pub(crate) redact: bool,
}

impl ChangeImpact {
    const NONE: Self = Self {
        theme: false,
        font_smoothing: false,
        appearance: false,
        shortcuts: false,
        settings_window: false,
        redact: false,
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
    const SETTINGS_WINDOW: Self = Self {
        settings_window: true,
        ..Self::NONE
    };
    const REDACT: Self = Self {
        redact: true,
        ..Self::SETTINGS_WINDOW
    };

    fn any(self) -> bool {
        self != Self::NONE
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
        if self.theme || self.font_smoothing || self.shortcuts || self.redact {
            cx.refresh_windows();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lab {
    HeadlessTabs,
}

const AVAILABLE_LABS: &[Lab] = &[Lab::HeadlessTabs];

pub(crate) struct PreferencesStore {
    labs: &'static [Lab],
    settings: Settings,
    writer: Writer<Settings>,
    on_change: fn(ChangeImpact, &mut App),
}

impl Global for PreferencesStore {}

impl PreferencesStore {
    fn open(path: PathBuf, on_change: fn(ChangeImpact, &mut App), cx: &App) -> Self {
        let settings = data_file::load_json(&path);
        let needs_backup = settings.is_err();
        let store = Self {
            labs: AVAILABLE_LABS,
            settings: settings.unwrap_or_default(),
            writer: Self::writer(path, needs_backup, cx),
            on_change,
        };
        if !needs_backup {
            store.save();
        }
        store
    }

    fn save(&self) {
        self.writer.submit(self.settings.clone());
    }

    fn writer(path: PathBuf, mut needs_backup: bool, cx: &App) -> Writer<Settings> {
        let save = move |value| {
            Self::write(&path, &value, &mut needs_backup)
                .err()
                .map(|error| {
                    tracing::warn!(%error, path = %path.display(), "couldn't save settings");
                    error.kind()
                })
        };
        Writer::new(Queue::Latest, save, cx)
    }

    fn write(path: &Path, settings: &Settings, needs_backup: &mut bool) -> io::Result<()> {
        if *needs_backup {
            if path.try_exists()? {
                data_file::move_aside(path)?;
            }
            *needs_backup = false;
        }
        data_file::write_json(path, settings)
    }
}

#[cfg(test)]
pub(crate) fn init(path: PathBuf, cx: &mut App) {
    load(path, |_, _| {}, cx);
}

#[cfg(test)]
pub(crate) fn preview(path: PathBuf, settings: Settings, cx: &mut App) {
    cx.set_global(PreferencesStore {
        labs: AVAILABLE_LABS,
        settings,
        writer: PreferencesStore::writer(path, false, cx),
        on_change: |_, _| {},
    });
}

pub(crate) fn load(path: PathBuf, on_change: fn(ChangeImpact, &mut App), cx: &mut App) {
    cx.set_global(PreferencesStore::open(path, on_change, cx));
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
    if changed || matches!(store.writer.state(), SaveState::Failed(_)) {
        store.save();
    }
    changed
}

pub(crate) fn save_state(cx: &App) -> SaveState {
    cx.try_global::<PreferencesStore>()
        .map_or(SaveState::Saved, |store| store.writer.state())
}

pub(crate) fn retry(cx: &App) {
    if matches!(save_state(cx), SaveState::Failed(_)) {
        cx.global::<PreferencesStore>().save();
    }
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

pub(crate) fn set_restart_scripts_at_launch(on: bool, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.restart_scripts_at_launch, on)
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

pub(crate) fn restart_scripts_at_launch(cx: &App) -> bool {
    get(cx).restart_scripts_at_launch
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

pub(crate) fn available_labs(cx: &App) -> &'static [Lab] {
    cx.global::<PreferencesStore>().labs
}

#[cfg(test)]
pub(crate) fn set_available_labs(labs: &'static [Lab], cx: &mut App) {
    cx.global_mut::<PreferencesStore>().labs = labs;
}

#[cfg(test)]
pub(crate) fn enable_headless_tabs(cx: &mut App) {
    set_available_labs(&[Lab::HeadlessTabs], cx);
    set_headless_tabs(true, cx);
}

pub(crate) fn headless_tabs(cx: &App) -> bool {
    let store = cx.global::<PreferencesStore>();
    store.settings.headless_tabs && store.labs.contains(&Lab::HeadlessTabs)
}

pub(crate) fn set_headless_tabs(on: bool, cx: &mut App) {
    change(cx, ChangeImpact::SETTINGS_WINDOW, |s| {
        replace(&mut s.headless_tabs, on)
    });
}

pub(crate) fn sidebar(cx: &App) -> bool {
    !get(cx).hide_sidebar
}

pub(crate) fn set_sidebar(open: bool, cx: &mut App) {
    persist(cx, |s| replace(&mut s.hide_sidebar, !open));
}

pub(crate) fn sidebar_width(cx: &App) -> SidebarWidth {
    get(cx).sidebar_width
}

pub(crate) fn set_sidebar_width(width: SidebarWidth, cx: &mut App) {
    persist(cx, |s| replace(&mut s.sidebar_width, width));
}

pub(crate) fn manager_sidebar(cx: &App) -> bool {
    !get(cx).hide_manager_sidebar
}

pub(crate) fn set_manager_sidebar(open: bool, cx: &mut App) {
    persist(cx, |s| replace(&mut s.hide_manager_sidebar, !open));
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

pub(crate) fn redact(cx: &App) -> bool {
    get(cx).redact
}

pub(crate) fn set_redact(on: bool, cx: &mut App) -> bool {
    change(cx, ChangeImpact::REDACT, |s| replace(&mut s.redact, on))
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
