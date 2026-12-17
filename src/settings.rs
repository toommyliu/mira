use mira_ui::StyledExt as _;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    Global, Hsla, InteractiveElement as _, IntoElement, KeyBinding, Keystroke, Menu, MenuItem,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, WindowAppearance, actions, div, linear_color_stop,
    linear_gradient, point, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, ColorToken, FOCUS_SCOPE, Theme,
    components::{Disclosure, Empty, Group, ShortcutField, ShortcutRefusal},
    h_flex,
    primitives::{
        Button, ColorPicker, Dialog, Icon, Input, InputEvent, Numeric, QrCode, Radio, RadioGroup,
        Scrollbar, Select, Switch, Tab, Tabs,
        button::{Size, Variant as ButtonVariant},
        text_field::Find,
    },
    theme::Typography,
    theme::{parse_hex, to_hex},
    v_flex,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod previews;

use crate::{
    data_file, packages, remote,
    ruffle::extras::Extras,
    ruffle_view::{CloseSession, bar_title, drag_area, window_bar},
    shortcuts::{self, Category, Overrides, Shortcut, Taken},
    single_window::{self, Spec},
    updates::Channel,
};

actions!(
    settings,
    [
        OpenSettings,
        UseSystemAppearance,
        UseLightAppearance,
        UseDarkAppearance
    ]
);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    fn variants(self) -> &'static [Variant] {
        match self {
            Appearance::System => &Variant::ALL,
            Appearance::Light => &[Variant::Light],
            Appearance::Dark => &[Variant::Dark],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    Light,
    Dark,
}

impl Variant {
    const ALL: [Variant; 2] = [Variant::Light, Variant::Dark];

    fn label(self) -> &'static str {
        match self {
            Variant::Light => "Light",
            Variant::Dark => "Dark",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Hex(Hsla);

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
struct FontSize<const MIN: u8, const MAX: u8, const DEFAULT: u8>(u8);

type TextSize = FontSize<11, 16, 13>;
type MonoSize = FontSize<9, 14, 11>;

impl<const MIN: u8, const MAX: u8, const DEFAULT: u8> FontSize<MIN, MAX, DEFAULT> {
    fn parse(text: &str) -> Option<Self> {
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
        Ok(Self(u8::deserialize(deserializer)?.clamp(MIN, MAX)))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Colors {
    light: BTreeMap<ColorToken, Hex>,
    dark: BTreeMap<ColorToken, Hex>,
}

impl Colors {
    fn of(&self, variant: Variant) -> &BTreeMap<ColorToken, Hex> {
        match variant {
            Variant::Light => &self.light,
            Variant::Dark => &self.dark,
        }
    }

    fn of_mut(&mut self, variant: Variant) -> &mut BTreeMap<ColorToken, Hex> {
        match variant {
            Variant::Light => &mut self.light,
            Variant::Dark => &mut self.dark,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Start {
    #[default]
    Client,
    Manager,
}

impl Start {
    const ALL: [Start; 2] = [Start::Client, Start::Manager];

    fn label(self) -> &'static str {
        match self {
            Start::Client => "Client",
            Start::Manager => "Manager",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum QuitShortcut {
    Direct,
    #[default]
    Hold,
    DoublePress,
}

impl QuitShortcut {
    const ALL: [Self; 3] = [Self::Direct, Self::Hold, Self::DoublePress];

    fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct",
            Self::Hold => "Hold",
            Self::DoublePress => "Double press",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Direct => "Press ⌘Q once to quit.",
            Self::Hold => "Hold ⌘Q or press it twice to quit.",
            Self::DoublePress => "Press ⌘Q twice to quit.",
        }
    }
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    start: Start,
    quit_shortcut: QuitShortcut,
    skip_close_confirmation: bool,
    hide_sidebar: bool,
    #[serde(rename = "tabLayout", alias = "tabRows")]
    tab_rows: TabRows,
    tab_height: TabHeight,
    appearance: Appearance,
    pointer_cursors: bool,
    font_smoothing: bool,
    font: Option<String>,
    mono_font: Option<String>,
    text_size: TextSize,
    mono_size: MonoSize,
    colors: Colors,
    script_folders: Vec<PathBuf>,
    skip_shop_warning: bool,
    skip_update_checks: bool,
    update_channel: Option<Channel>,
    separate_aqw_settings: bool,
    hidden_recent_scripts: Vec<PathBuf>,
    start_replacements: bool,
    collapsed_sources: CollapsedSources,
    player: Player,
    remote_access: bool,
    tailscale: bool,
    extras: Extras,
    #[serde(with = "shortcuts")]
    shortcuts: Overrides,
}

impl Settings {
    fn theme(&self, variant: Variant) -> Theme {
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

    fn variant(&self, window: WindowAppearance) -> Variant {
        match self.appearance {
            Appearance::Light => Variant::Light,
            Appearance::Dark => Variant::Dark,
            Appearance::System if Theme::for_window(window).dark_mode => Variant::Dark,
            Appearance::System => Variant::Light,
        }
    }

    fn reset(&mut self, pane: Pane) {
        let Settings {
            appearance,
            pointer_cursors,
            font_smoothing,
            font,
            mono_font,
            text_size,
            mono_size,
            colors,
            shortcuts,
            ..
        } = Settings::default();
        match pane {
            Pane::General | Pane::Remote => {}
            Pane::Appearance => {
                self.appearance = appearance;
                self.pointer_cursors = pointer_cursors;
                self.font_smoothing = font_smoothing;
                self.font = font;
                self.mono_font = mono_font;
                self.text_size = text_size;
                self.mono_size = mono_size;
                self.colors = colors;
            }
            Pane::Shortcuts => self.shortcuts = shortcuts,
        }
    }

    fn set_color(&mut self, variant: Variant, token: ColorToken, color: Hsla) {
        self.colors.of_mut(variant).remove(&token);
        if to_hex(self.theme(variant).color(token)) != to_hex(color) {
            self.colors.of_mut(variant).insert(token, Hex(color));
        }
    }

    fn load(path: &Path) -> io::Result<Self> {
        Ok(data_file::read_json(path)?.unwrap_or_default())
    }

    #[cfg(test)]
    fn save(&self, path: &Path) -> io::Result<()> {
        data_file::write_json(path, self)
    }
}

#[derive(Default)]
struct Preferences {
    value: Settings,
    pending: bool,
    needs_backup: bool,
}

impl From<Settings> for Preferences {
    fn from(value: Settings) -> Self {
        Self {
            value,
            pending: false,
            needs_backup: false,
        }
    }
}

impl std::ops::Deref for Preferences {
    type Target = Settings;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl Preferences {
    fn load(path: &Path) -> Self {
        match data_file::read_json::<Settings>(path) {
            Ok(value) => Self::from(value.unwrap_or_default()),
            Err(error) => {
                data_file::set_aside(path, &error);
                Self {
                    needs_backup: !matches!(path.try_exists(), Ok(false)),
                    ..Self::default()
                }
            }
        }
    }

    fn edit(&mut self, edit: impl FnOnce(&mut Settings)) -> bool {
        let before = self.value.clone();
        edit(&mut self.value);
        let changed = self.value != before;
        self.pending |= changed;
        changed
    }

    fn save(&mut self, path: &Path) -> io::Result<()> {
        if self.pending {
            if self.needs_backup {
                if path.try_exists()? {
                    data_file::move_aside(path)?;
                }
                self.needs_backup = false;
            }
            data_file::write_json(path, &self.value)?;
            self.pending = false;
        }
        Ok(())
    }
}

struct Store {
    path: PathBuf,
    settings: Preferences,
    on_change: fn(&mut App),
}

impl Global for Store {}

impl Store {
    fn open(path: PathBuf, on_change: fn(&mut App)) -> Self {
        let mut settings = Preferences::load(&path);
        settings.pending = !settings.needs_backup;
        let mut store = Self {
            path,
            settings,
            on_change,
        };
        store.save();
        store
    }

    fn save(&mut self) {
        if let Err(error) = self.settings.save(&self.path) {
            tracing::warn!(%error, path = %self.path.display(), "couldn't save settings");
        }
    }
}

const SETTINGS_WIDTH: f32 = 720.0;
const SETTINGS_HEIGHT: f32 = 600.0;
const SETTINGS_MIN_WIDTH: f32 = 620.0;
const SETTINGS_MIN_HEIGHT: f32 = 400.0;

pub(crate) fn copy_for_preview(from: &Path, to: &Path) -> io::Result<()> {
    let settings = Settings {
        remote_access: false,
        skip_update_checks: true,
        ..Settings::load(from)?
    };
    data_file::write_json(to, &settings)
}

pub(crate) fn init(path: PathBuf, on_change: fn(&mut App), cx: &mut App) {
    cx.set_global(Store::open(path, on_change));
    apply(cx);
    cx.bind_keys([KeyBinding::new("cmd-,", OpenSettings, None)]);
    cx.on_action(|_: &OpenSettings, cx| cx.defer(open));
    cx.on_action(|_: &UseSystemAppearance, cx| choose(Appearance::System, cx));
    cx.on_action(|_: &UseLightAppearance, cx| choose(Appearance::Light, cx));
    cx.on_action(|_: &UseDarkAppearance, cx| choose(Appearance::Dark, cx));
}

pub(crate) fn follow_system(window: &mut Window) {
    window
        .observe_window_appearance(|_, cx| {
            if cx.global::<Store>().settings.appearance == Appearance::System {
                apply(cx);
            }
        })
        .detach();
}

pub(crate) fn appearance_menu(cx: &App) -> MenuItem {
    let chosen = cx.global::<Store>().settings.appearance;
    MenuItem::submenu(Menu {
        name: "Appearance".into(),
        disabled: false,
        items: vec![
            MenuItem::action("System", UseSystemAppearance).checked(chosen == Appearance::System),
            MenuItem::action("Light", UseLightAppearance).checked(chosen == Appearance::Light),
            MenuItem::action("Dark", UseDarkAppearance).checked(chosen == Appearance::Dark),
        ],
    })
}

pub(crate) fn start(cx: &App) -> Start {
    cx.global::<Store>().settings.start
}

pub(crate) fn quit_shortcut(cx: &App) -> QuitShortcut {
    cx.global::<Store>().settings.quit_shortcut
}

pub(crate) fn confirm_close(cx: &App) -> bool {
    !cx.global::<Store>().settings.skip_close_confirmation
}

pub(crate) fn set_confirm_close(on: bool, cx: &mut App) {
    change(cx, |settings| settings.skip_close_confirmation = !on);
}

pub(crate) fn update_channel(cx: &App) -> Channel {
    cx.global::<Store>()
        .settings
        .update_channel
        .unwrap_or_else(Channel::running)
}

pub(crate) fn check_updates(cx: &App) -> bool {
    !cx.global::<Store>().settings.skip_update_checks
}

pub(crate) fn separate_aqw_settings(cx: &App) -> bool {
    cx.global::<Store>().settings.separate_aqw_settings
}

pub(crate) fn sidebar(cx: &App) -> bool {
    !cx.global::<Store>().settings.hide_sidebar
}

pub(crate) fn set_sidebar(open: bool, cx: &mut App) {
    change(cx, |settings| settings.hide_sidebar = !open);
}

pub(crate) fn tab_rows(cx: &App) -> TabRows {
    cx.global::<Store>().settings.tab_rows
}

pub(crate) fn set_tab_rows(rows: TabRows, cx: &mut App) {
    if persist(cx, |settings| settings.tab_rows = rows) {
        cx.refresh_windows();
    }
}

pub(crate) fn tab_height(cx: &App) -> TabHeight {
    cx.global::<Store>().settings.tab_height
}

pub(crate) fn set_tab_height(height: TabHeight, cx: &mut App) {
    if persist(cx, |settings| settings.tab_height = height) {
        cx.refresh_windows();
    }
}

pub(crate) fn start_replacements(cx: &App) -> bool {
    cx.global::<Store>().settings.start_replacements
}

pub(crate) fn set_start_replacements(on: bool, cx: &mut App) {
    persist(cx, |settings| settings.start_replacements = on);
}

pub(crate) fn collapsed_sources(cx: &App) -> CollapsedSources {
    cx.global::<Store>().settings.collapsed_sources
}

pub(crate) fn collapse_sources(cx: &mut App, edit: impl FnOnce(&mut CollapsedSources)) {
    persist(cx, |settings| edit(&mut settings.collapsed_sources));
}

pub(crate) fn player(cx: &App) -> Player {
    cx.global::<Store>().settings.player
}

pub(crate) fn change_player(cx: &mut App, edit: impl FnOnce(&mut Player)) {
    persist(cx, |settings| edit(&mut settings.player));
}

pub(crate) fn remote_access(cx: &App) -> bool {
    cx.global::<Store>().settings.remote_access
}

fn set_remote_access(on: bool, cx: &mut App) {
    change(cx, |settings| settings.remote_access = on);
    crate::remote::sync(cx);
}

pub(crate) fn tailscale(cx: &App) -> bool {
    cx.global::<Store>().settings.tailscale
}

fn set_tailscale(on: bool, cx: &mut App) {
    change(cx, |settings| settings.tailscale = on);
    crate::remote::sync(cx);
}

pub(crate) fn extras(cx: &App) -> Extras {
    cx.global::<Store>().settings.extras
}

pub(crate) fn set_extras(extras: Extras, cx: &mut App) {
    persist(cx, |settings| settings.extras = extras);
}

pub(crate) fn script_folders(cx: &App) -> &[PathBuf] {
    &cx.global::<Store>().settings.script_folders
}

pub(crate) fn add_script_folder(folder: PathBuf, cx: &mut App) {
    change(cx, |settings| {
        if !settings.script_folders.contains(&folder) {
            settings.script_folders.push(folder);
        }
    });
}

pub(crate) fn replace_script_folder(old: &Path, new: PathBuf, cx: &mut App) {
    if old == new {
        return;
    }
    change(cx, |settings| {
        let folders = &mut settings.script_folders;
        if folders.contains(&new) {
            folders.retain(|kept| kept != old);
        } else if let Some(slot) = folders.iter_mut().find(|kept| *kept == old) {
            *slot = new;
        }
    });
}

pub(crate) fn remove_script_folder(folder: &Path, cx: &mut App) {
    change(cx, |settings| {
        settings.script_folders.retain(|kept| kept != folder);
    });
}

pub(crate) fn hidden_recent_scripts(cx: &App) -> &[PathBuf] {
    &cx.global::<Store>().settings.hidden_recent_scripts
}

pub(crate) fn hide_recent_script(script: PathBuf, cx: &mut App) {
    change(cx, |settings| {
        if !settings.hidden_recent_scripts.contains(&script) {
            settings.hidden_recent_scripts.push(script);
        }
    });
}

pub(crate) fn show_recent_script(script: &Path, cx: &mut App) {
    change(cx, |settings| {
        settings
            .hidden_recent_scripts
            .retain(|hidden| hidden != script);
    });
}

pub(crate) fn shop_warning(cx: &App) -> bool {
    !cx.global::<Store>().settings.skip_shop_warning
}

pub(crate) fn set_shop_warning(on: bool, cx: &mut App) {
    change(cx, |settings| settings.skip_shop_warning = !on);
}

pub(crate) fn shortcuts(cx: &App) -> &Overrides {
    &cx.global::<Store>().settings.shortcuts
}

fn set_shortcut(shortcut: Shortcut, keys: Option<Keystroke>, cx: &mut App) -> Result<(), Taken> {
    let os = cx.platform_info().os;
    let mut overrides = shortcuts(cx).clone();
    shortcuts::assign(
        &mut overrides,
        shortcut,
        keys.map(|keys| mira_ui::keyboard::pressed(&keys).unparse(os)),
        |keys| shortcuts::reserved(keys, cx),
    )?;
    change(cx, |settings| settings.shortcuts = overrides);
    Ok(())
}

fn choose(appearance: Appearance, cx: &mut App) {
    change(cx, |settings| settings.appearance = appearance);
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    if persist(cx, edit) {
        let on_change = cx.global::<Store>().on_change;
        apply(cx);
        on_change(cx);
    }
}

fn persist(cx: &mut App, edit: impl FnOnce(&mut Settings)) -> bool {
    let store = cx.global_mut::<Store>();
    let changed = store.settings.edit(edit);
    store.save();
    changed
}

fn apply(cx: &mut App) {
    let settings = &cx.global::<Store>().settings;
    mira_platform::set_font_smoothing(settings.font_smoothing);
    let theme = settings.theme(settings.variant(cx.window_appearance()));
    cx.set_global(theme);
    cx.refresh_windows();
}

fn reset_button(
    id: impl std::fmt::Debug,
    label: &str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::icon(
        SharedString::from(format!("{id:?}-reset")),
        Icon::RotateCcw,
        format!("Reset {}", label.to_lowercase()),
    )
    .size(Size::Small)
    .tooltip("Reset")
    .on_click(move |_, window, cx| on_click(window, cx))
}

fn with_action(action: Option<Button>, control: impl IntoElement, theme: &Theme) -> gpui::Div {
    h_flex()
        .gap(theme.space(1.0))
        .children(action)
        .child(control)
}

fn reset_size(input: &Entity<Input>, default: u8) -> impl Fn(&mut Window, &mut App) + 'static {
    let input = input.clone();
    move |_, cx| input.update(cx, |input, cx| input.set_text(default.to_string(), cx))
}

fn sized(input: Entity<Input>, theme: &Theme) -> gpui::Div {
    h_flex()
        .gap(theme.space(1.5))
        .child(div().w(px(48.0)).child(input))
        .child(div().text_color(theme.muted_foreground).child("px"))
}

fn size_input<const MIN: u8, const MAX: u8, const DEFAULT: u8>(
    label: &'static str,
    size: FontSize<MIN, MAX, DEFAULT>,
    apply: fn(&mut Settings, FontSize<MIN, MAX, DEFAULT>),
    cx: &mut Context<SettingsWindow>,
) -> (Entity<Input>, Subscription) {
    let input = cx.new(|cx| {
        let mut input = Input::new(label, cx)
            .numeric(Numeric {
                min: i64::from(MIN),
                max: i64::from(MAX),
                step: 1,
            })
            .small();
        input.set_text(size.0.to_string(), cx);
        input
    });
    let changes = cx.subscribe(&input, move |_, input, event, cx| {
        if !matches!(event, InputEvent::Changed) {
            return;
        }
        let size = FontSize::<MIN, MAX, DEFAULT>::parse(input.read(cx).text());
        input.update(cx, |input, cx| input.set_invalid(size.is_none(), cx));
        if let Some(size) = size {
            change(cx, |settings| apply(settings, size));
        }
    });
    (input, changes)
}

fn font_select(
    id: &'static str,
    label: &'static str,
    defaults: &[(&'static str, Option<&'static str>)],
    installed: &[SharedString],
    current: Option<&str>,
    apply: fn(&mut Settings, Option<String>),
) -> Select {
    let mut labels: Vec<SharedString> = Vec::new();
    let mut families: Vec<Option<SharedString>> = Vec::new();
    for &(name, family) in defaults {
        labels.push(name.into());
        families.push(family.map(SharedString::from));
    }
    for name in installed {
        labels.push(name.clone());
        families.push(Some(name.clone()));
    }
    let chosen = families
        .iter()
        .position(|family| family.as_deref() == current)
        .unwrap_or_else(|| {
            let font: SharedString = current.unwrap_or_default().to_owned().into();
            labels.push(font.clone());
            families.push(Some(font));
            families.len() - 1
        });
    Select::new(id, label, labels, Some(chosen))
        .width(px(176.0))
        .on_select(move |index, _, cx| {
            let font = families[index].as_ref().map(ToString::to_string);
            change(cx, |settings| apply(settings, font));
        })
}

fn colors(
    title: &'static str,
    shown: bool,
    tokens: &[ColorToken],
    settings: &Settings,
    themes: [&Theme; 2],
    cx: &App,
) -> Section {
    let theme = cx.theme();
    let layout = theme.layout;
    let variants = settings.appearance.variants();
    let reset_slot = layout.control_sm;
    let cell = reset_slot + layout.space(1.0) + ColorPicker::width(theme);
    let column = |text: &'static str| {
        div()
            .w(cell)
            .pl(reset_slot + layout.space(1.0))
            .flex()
            .justify_center()
            .child(text)
    };
    let header = h_flex()
        .gap(layout.space(2.0))
        .children(variants.iter().map(|variant| column(variant.label())));
    let section = Section {
        title: shown.then_some(title.into()),
        search_title: Some(title.into()),
        heading: None,
        header_end: Some(header.into_any_element()),
        rows: Vec::new(),
    };
    tokens.iter().fold(section, |section, &token| {
        let cells = variants.iter().map(|&variant| {
            let shown = match variant {
                Variant::Light => themes[0],
                Variant::Dark => themes[1],
            };
            let name = format!("{} {}", variant.label(), token.label().to_lowercase());
            let reset = settings.colors.of(variant).contains_key(&token).then(|| {
                reset_button((variant, token), &name, move |_, cx| {
                    change(cx, |settings| {
                        settings.colors.of_mut(variant).remove(&token);
                    })
                })
            });
            h_flex()
                .w(cell)
                .gap(layout.space(1.0))
                .child(div().flex_none().w(reset_slot).children(reset))
                .child(
                    ColorPicker::new(
                        SharedString::from(format!("{variant:?}-{token:?}")),
                        name,
                        shown.color(token),
                    )
                    .on_change(move |color, _, cx| {
                        change(cx, |settings| settings.set_color(variant, token, color))
                    }),
                )
        });
        section.row(Row::new(
            token.label(),
            None,
            h_flex().gap(layout.space(2.0)).children(cells),
        ))
    })
}

fn open(cx: &mut App) {
    single_window::open(
        Spec {
            name: "settings",
            title: "Settings",
            size: size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
            min_size: size(px(SETTINGS_MIN_WIDTH), px(SETTINGS_MIN_HEIGHT)),
            root: |settings: &SettingsWindow| &settings.focus,
        },
        |_, _, _| {},
        |_, cx| {
            cx.new(|cx| {
                let settings = SettingsWindow::new(cx);
                settings.load_fonts(cx);
                settings
            })
        },
        cx,
    )
    .detach();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    General,
    Appearance,
    Shortcuts,
    Remote,
}

impl Pane {
    const ALL: [Pane; 4] = [
        Pane::General,
        Pane::Appearance,
        Pane::Shortcuts,
        Pane::Remote,
    ];

    fn label(self) -> &'static str {
        match self {
            Pane::General => "General",
            Pane::Appearance => "Appearance",
            Pane::Shortcuts => "Shortcuts",
            Pane::Remote => "Remote access",
        }
    }

    fn resets(self) -> bool {
        matches!(self, Pane::Appearance | Pane::Shortcuts)
    }

    fn changed(self, settings: &Settings) -> bool {
        let mut reset = settings.clone();
        reset.reset(self);
        reset != *settings
    }

    fn reset_description(self) -> &'static str {
        match self {
            Pane::General | Pane::Remote => "",
            Pane::Appearance => {
                "Mode, colors, fonts, font sizes, font smoothing and pointer cursors go back to their defaults."
            }
            Pane::Shortcuts => "Every shortcut goes back to its default.",
        }
    }
}

fn remote_access_section(
    on: bool,
    pair: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Section {
    let status = remote::status(cx);
    let description: SharedString = match &status {
        remote::Status::Loading => "Checking paired devices…".into(),
        remote::Status::Off => "See and control your tabs in a browser.".into(),
        remote::Status::On => format!("Open {} on this Mac.", remote::LOOPBACK).into(),
        remote::Status::Failed(problem) => problem.clone(),
    };
    let theme = cx.theme();
    let open_here =
        (status == remote::Status::On).then(|| open_button("open-dashboard", remote::LOOPBACK));
    let section = Section::default().row(Row {
        label: "Web dashboard".into(),
        description: Some(description),
        control: with_action(
            open_here,
            Switch::new("remote-access", "Web dashboard", on)
                .hide_label()
                .on_toggle(|on, _, cx| set_remote_access(on, cx)),
            theme,
        )
        .into_any_element(),
    });
    let Some(reach) = remote::reach(cx).filter(|_| status == remote::Status::On) else {
        return section;
    };
    let reached: SharedString = match &reach {
        remote::Reach::Off => "Open the dashboard from other devices on your tailnet.".into(),
        remote::Reach::Checking => "Checking…".into(),
        remote::Reach::Connected(origin) => format!("Open {origin} on your other devices.").into(),
        remote::Reach::Failed(problem) => problem.clone(),
    };
    let open_tailnet = match &reach {
        remote::Reach::Connected(origin) => Some(open_button("open-tailnet", origin.clone())),
        remote::Reach::Off | remote::Reach::Checking | remote::Reach::Failed(_) => None,
    };
    let section = section.row(Row {
        label: "Tailscale".into(),
        description: Some(reached),
        control: with_action(
            open_tailnet,
            Switch::new("tailscale", "Tailscale", tailscale(cx))
                .hide_label()
                .on_toggle(|on, _, cx| set_tailscale(on, cx)),
            theme,
        )
        .into_any_element(),
    });
    let label = match reach {
        remote::Reach::Connected(_) => "Pair a device",
        remote::Reach::Off | remote::Reach::Checking | remote::Reach::Failed(_) => "Pair a browser",
    };
    section.row(Row::new(
        label,
        None,
        Button::new("pair-device", "Pair…")
            .size(Size::Small)
            .on_click(pair),
    ))
}

fn open_button(id: &'static str, url: impl Into<SharedString>) -> Button {
    let url = url.into();
    Button::icon(id, Icon::ArrowUpRight, "Open in browser")
        .size(Size::Small)
        .tooltip("Open in browser")
        .on_click(move |_, _, cx| cx.open_url(&url))
}

fn paired_devices_section(cx: &App) -> Option<Section> {
    let devices = remote::paired(cx);
    let unsaved = remote::unsaved(cx);
    if devices.is_empty() && unsaved.is_none() {
        return None;
    }
    let now = remote::now();
    let mut section = Section::titled("Paired devices");
    if !devices.is_empty() {
        section.header_end = Some(
            Button::new("revoke-all-devices", "Revoke all")
                .size(Size::Small)
                .variant(ButtonVariant::Ghost)
                .on_click(|_, _, cx| remote::revoke(None, cx))
                .into_any_element(),
        );
    }
    if let Some(problem) = unsaved {
        section = section.row(Row {
            label: "Couldn’t save devices".into(),
            description: Some(
                format!("Revoked devices stay signed out until Mira quits. {problem}").into(),
            ),
            control: Button::new("save-devices", "Try again")
                .size(Size::Small)
                .on_click(|_, _, cx| remote::save_devices(cx))
                .into_any_element(),
        });
    }
    for (index, device) in devices.into_iter().enumerate() {
        let id = device.id.clone();
        section = section.row(Row {
            label: device.label.into(),
            description: Some(
                format!(
                    "{} · {}",
                    if device.origin == remote::LOOPBACK {
                        "This Mac"
                    } else {
                        "Tailscale"
                    },
                    used(now, device.last_used)
                )
                .into(),
            ),
            control: Button::new(("revoke-device", index), "Revoke")
                .size(Size::Small)
                .on_click(move |_, _, cx| remote::revoke(Some(id.clone()), cx))
                .into_any_element(),
        });
    }
    Some(section)
}

fn used(now: u64, at: u64) -> String {
    match now.saturating_sub(at) / (24 * 60 * 60) {
        0 => "Used today".to_owned(),
        1 => "Used yesterday".to_owned(),
        days => format!("Used {days} days ago"),
    }
}

struct Row {
    label: SharedString,
    description: Option<SharedString>,
    control: AnyElement,
}

impl Row {
    fn new(
        label: impl Into<SharedString>,
        description: Option<&'static str>,
        control: impl IntoElement,
    ) -> Self {
        Self {
            label: label.into(),
            description: description.map(SharedString::from),
            control: control.into_any_element(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        contains(&self.label, query)
            || self
                .description
                .as_ref()
                .is_some_and(|description| contains(description, query))
    }
}

#[derive(Default)]
struct Section {
    title: Option<SharedString>,
    search_title: Option<SharedString>,
    heading: Option<AnyElement>,
    header_end: Option<AnyElement>,
    rows: Vec<Row>,
}

impl Section {
    fn titled(title: impl Into<SharedString>) -> Self {
        Self {
            title: Some(title.into()),
            ..Self::default()
        }
    }

    fn row(mut self, row: Row) -> Self {
        self.rows.push(row);
        self
    }

    fn into_group(self) -> Group {
        let title = self
            .heading
            .or_else(|| self.title.map(IntoElement::into_any_element));
        let group = title
            .into_iter()
            .fold(Group::new(), |group, title| group.title(title));
        let group = self
            .header_end
            .into_iter()
            .fold(group, |group, end| group.header_end(end));
        self.rows.into_iter().fold(group, |group, row| {
            group.row(row.label, row.description, row.control)
        })
    }
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

struct SettingsWindow {
    focus: FocusHandle,
    page_scrolls: [ScrollHandle; Pane::ALL.len()],
    search_scroll: ScrollHandle,
    pane: Pane,
    advanced: bool,
    search: Entity<Input>,
    text_size: Entity<Input>,
    mono_size: Entity<Input>,
    fonts: Rc<[SharedString]>,
    github_token: Entity<Input>,
    resetting: Option<Pane>,
    pairing: Option<Pairing>,
    _subscriptions: [Subscription; 4],
}

struct Pairing {
    invite: remote::Invite,
    code: Option<QrCode>,
    closed: bool,
}

impl SettingsWindow {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<remote::Remote>(|_, cx| cx.notify())
            .detach();
        let saved = packages::packages(cx)
            .read(cx)
            .token()
            .unwrap_or_default()
            .to_owned();
        let github_token = cx.new(|cx| {
            let mut input = Input::new("GitHub token", cx)
                .password()
                .placeholder("Optional");
            input.set_text(saved, cx);
            input
        });
        let search = cx.new(|cx| {
            Input::new("Search settings", cx)
                .placeholder("Search")
                .search()
        });
        let token_changes = cx.subscribe(&github_token, |_, input, event, cx| {
            if !matches!(event, InputEvent::Changed) {
                return;
            }
            let text = input.read(cx).text().to_owned();
            let saved =
                packages::packages(cx).update(cx, |packages, cx| packages.set_token(&text, cx));
            if let Err(error) = saved {
                tracing::error!(%error, "couldn't save the GitHub token");
            }
        });
        let settings = &cx.global::<Store>().settings;
        let (text_size, size_changes) = size_input(
            "Interface font size",
            settings.text_size,
            |settings, size| settings.text_size = size,
            cx,
        );
        let settings = &cx.global::<Store>().settings;
        let (mono_size, mono_changes) = size_input(
            "Code font size",
            settings.mono_size,
            |settings, size| settings.mono_size = size,
            cx,
        );
        let search_changes = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Changed) {
                this.search_scroll.set_offset(point(px(0.0), px(0.0)));
                cx.notify();
            }
        });
        Self {
            focus: cx.focus_handle(),
            page_scrolls: std::array::from_fn(|_| ScrollHandle::new()),
            search_scroll: ScrollHandle::new(),
            pane: Pane::General,
            advanced: false,
            resetting: None,
            pairing: None,
            search,
            text_size,
            mono_size,
            fonts: Rc::from([]),
            github_token,
            _subscriptions: [token_changes, search_changes, size_changes, mono_changes],
        }
    }

    fn load_fonts(&self, cx: &mut Context<Self>) {
        let system = cx.text_system().clone();
        #[expect(
            clippy::disallowed_methods,
            reason = "this is the background task the ban asks for"
        )]
        let names = cx.background_spawn(async move {
            system
                .all_font_names()
                .into_iter()
                .filter(|name| !name.starts_with('.'))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let names = names.await;
            let _ = this.update(cx, |this, cx| {
                this.fonts = names.into_iter().map(SharedString::from).collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn blocks(&self, pane: Pane, advanced: bool, cx: &mut Context<Self>) -> Vec<Section> {
        match pane {
            Pane::General => self.general(cx),
            Pane::Appearance => self.appearance(advanced, cx),
            Pane::Shortcuts => self.shortcuts(cx),
            Pane::Remote => {
                let pair = cx.listener(|this, _, _, cx| this.pair(cx));
                let on = cx.global::<Store>().settings.remote_access;
                [remote_access_section(on, pair, cx)]
                    .into_iter()
                    .chain(paired_devices_section(cx))
                    .collect()
            }
        }
    }

    fn general(&self, cx: &App) -> Vec<Section> {
        let settings = &cx.global::<Store>().settings;
        let theme = cx.theme();
        let starts = Start::ALL
            .map(|start| {
                let preview = match start {
                    Start::Client => previews::client(theme),
                    Start::Manager => previews::manager(theme),
                };
                Radio::new(start.label()).preview(preview.w(previews::WIDE).h(previews::HEIGHT))
            })
            .into_iter()
            .collect();
        let start = Start::ALL.iter().position(|&start| start == settings.start);
        let quit = QuitShortcut::ALL
            .iter()
            .position(|&mode| mode == settings.quit_shortcut);
        let channel = settings.update_channel.unwrap_or_else(Channel::running);
        vec![
            Section::default().row(Row::new(
                "Open at launch",
                None,
                RadioGroup::new("start", "Open at launch", starts, start).on_select(
                    |index, _, cx| change(cx, |settings| settings.start = Start::ALL[index]),
                ),
            )),
            Section::titled("Confirmations")
                .row(Row::new(
                    "Quit shortcut",
                    Some(settings.quit_shortcut.description()),
                    Select::new(
                        "quit-shortcut",
                        "Quit shortcut",
                        QuitShortcut::ALL.map(QuitShortcut::label),
                        quit,
                    )
                    .width(px(136.0))
                    .on_select(|index, _, cx| {
                        change(cx, |settings| {
                            settings.quit_shortcut = QuitShortcut::ALL[index]
                        })
                    }),
                ))
                .row(Row::new(
                    "Close confirmation",
                    Some("Ask if closing a tab or window would stop a script."),
                    Switch::new(
                        "confirm-close",
                        "Close confirmation",
                        !settings.skip_close_confirmation,
                    )
                    .hide_label()
                    .on_toggle(|on, _, cx| set_confirm_close(on, cx)),
                ))
                .row(Row::new(
                    "Shop load warning",
                    Some("Ask before loading a shop by ID."),
                    Switch::new("shop-warning", "Shop load warning", shop_warning(cx))
                        .hide_label()
                        .on_toggle(|on, _, cx| set_shop_warning(on, cx)),
                )),
            Section::titled("Client").row(Row::new(
                "Separate AQW settings",
                Some("Each account keeps its own in-game options and keybinds."),
                Switch::new(
                    "separate-aqw-settings",
                    "Separate AQW settings",
                    settings.separate_aqw_settings,
                )
                .hide_label()
                .on_toggle(|on, _, cx| {
                    change(cx, |settings| settings.separate_aqw_settings = on);
                }),
            )),
            Section::titled("Updates")
                .row(Row::new(
                    "Check automatically",
                    Some("Look for Mira and package updates at launch and every 4 hours."),
                    Switch::new(
                        "check-updates-automatically",
                        "Check automatically",
                        !settings.skip_update_checks,
                    )
                    .hide_label()
                    .on_toggle(|on, _, cx| {
                        change(cx, |settings| settings.skip_update_checks = !on);
                        if on {
                            crate::updates::Updates::check(false, cx).detach();
                            crate::packages::packages(cx)
                                .update(cx, |packages, cx| packages.check_when_idle(true, cx));
                        }
                    }),
                ))
                .row(Row::new(
                    "Channel",
                    Some(channel.description()),
                    Select::new(
                        "update-channel",
                        "Update channel",
                        Channel::ALL.map(Channel::label),
                        Channel::ALL.iter().position(|&option| option == channel),
                    )
                    .width(px(136.0))
                    .disabled(matches!(
                        cx.try_global::<crate::updates::Updates>(),
                        Some(crate::updates::Updates::Restarting(_))
                    ))
                    .on_select(|index, _, cx| {
                        let picked = Channel::ALL[index];
                        if update_channel(cx) != picked {
                            change(cx, |settings| settings.update_channel = Some(picked));
                            crate::updates::Updates::channel_changed(cx);
                        }
                    }),
                )),
            Section::titled("GitHub").row(Row::new(
                "Token",
                Some("For private script packages and higher GitHub rate limits."),
                div().w(px(200.0)).child(self.github_token.clone()),
            )),
        ]
    }

    fn appearance(&self, advanced: bool, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = &cx.global::<Store>().settings;
        let light = settings.theme(Variant::Light);
        let dark = settings.theme(Variant::Dark);
        let modes = Appearance::ALL
            .map(|appearance| {
                let preview = match appearance {
                    Appearance::System => previews::split(&light, &dark),
                    Appearance::Light => previews::theme(&light),
                    Appearance::Dark => previews::theme(&dark),
                };
                Radio::new(appearance.label())
                    .preview(preview.w(previews::NARROW).h(previews::HEIGHT))
            })
            .into_iter()
            .collect();
        let chosen = Appearance::ALL
            .iter()
            .position(|&appearance| appearance == settings.appearance);
        let theme = cx.theme();
        let this = cx.weak_entity();
        let disclosure = h_flex()
            .child(Disclosure::new("advanced", "Advanced", advanced).on_toggle(
                move |open, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.advanced = open;
                        cx.notify();
                    });
                },
            ))
            .into_any_element();
        let mut blocks = vec![
            Section::default().row(Row::new(
                "Mode",
                None,
                RadioGroup::new("appearance", "Mode", modes, chosen)
                    .on_select(|index, _, cx| choose(Appearance::ALL[index], cx)),
            )),
            colors(
                "Colors",
                true,
                &ColorToken::SEEDS,
                settings,
                [&light, &dark],
                cx,
            ),
            Section::titled("Text")
                .row(Row::new(
                    "Interface font",
                    None,
                    with_action(
                        settings.font.is_some().then(|| {
                            reset_button("font", "Interface font", |_, cx| {
                                change(cx, |settings| settings.font = None)
                            })
                        }),
                        font_select(
                            "font",
                            "Interface font",
                            &[("System", None)],
                            &self.fonts,
                            settings.font.as_deref(),
                            |settings, font| settings.font = font,
                        ),
                        theme,
                    ),
                ))
                .row(Row::new(
                    "Interface font size",
                    None,
                    with_action(
                        (settings.text_size != TextSize::default()).then(|| {
                            reset_button(
                                "text-size",
                                "Interface font size",
                                reset_size(&self.text_size, TextSize::default().0),
                            )
                        }),
                        sized(self.text_size.clone(), theme),
                        theme,
                    ),
                )),
        ];
        let section = Section {
            search_title: Some("Advanced".into()),
            heading: Some(disclosure),
            ..Section::default()
        };
        if !advanced {
            blocks.push(section);
        } else {
            blocks.push(
                section
                    .row(Row::new(
                        "Code font",
                        None,
                        with_action(
                            settings.mono_font.is_some().then(|| {
                                reset_button("mono-font", "Code font", |_, cx| {
                                    change(cx, |settings| settings.mono_font = None)
                                })
                            }),
                            font_select(
                                "mono-font",
                                "Code font",
                                &[("System", None)],
                                &self.fonts,
                                settings.mono_font.as_deref(),
                                |settings, font| settings.mono_font = font,
                            ),
                            theme,
                        ),
                    ))
                    .row(Row::new(
                        "Code font size",
                        None,
                        with_action(
                            (settings.mono_size != MonoSize::default()).then(|| {
                                reset_button(
                                    "mono-size",
                                    "Code font size",
                                    reset_size(&self.mono_size, MonoSize::default().0),
                                )
                            }),
                            sized(self.mono_size.clone(), theme),
                            theme,
                        ),
                    ))
                    .row(Row::new(
                        "Font smoothing",
                        Some("Use thinner text instead of the macOS default."),
                        Switch::new("font-smoothing", "Font smoothing", !settings.font_smoothing)
                            .hide_label()
                            .on_toggle(|on, _, cx| {
                                change(cx, |settings| settings.font_smoothing = !on)
                            }),
                    ))
                    .row(Row::new(
                        "Use pointer cursors",
                        Some("Show a hand cursor over clickable controls."),
                        Switch::new(
                            "pointer-cursors",
                            "Use pointer cursors",
                            settings.pointer_cursors,
                        )
                        .hide_label()
                        .on_toggle(|on, _, cx| {
                            change(cx, |settings| settings.pointer_cursors = on)
                        }),
                    )),
            );
            blocks.push(colors(
                "Advanced colors",
                false,
                &ColorToken::ADVANCED,
                settings,
                [&light, &dark],
                cx,
            ));
        }
        blocks
    }

    fn shortcuts(&self, cx: &mut Context<Self>) -> Vec<Section> {
        Category::ALL
            .into_iter()
            .map(|category| self.category(category, cx))
            .collect()
    }

    fn category(&self, category: Category, cx: &mut Context<Self>) -> Section {
        let layout = cx.theme().layout;
        let os = cx.platform_info().os;
        let overrides = shortcuts(cx);
        Shortcut::ALL
            .iter()
            .filter(|shortcut| shortcut.category() == category)
            .fold(Section::titled(category.label()), |section, &shortcut| {
                let keys = shortcut
                    .keys(overrides)
                    .and_then(|keys| Keystroke::parse_with_os(keys, os).ok());
                let record = move |keys: Option<Keystroke>, _: &mut Window, cx: &mut App| {
                    set_shortcut(shortcut, keys, cx).map_err(|taken| match taken {
                        Taken::Reserved => ShortcutRefusal::Reserved,
                        Taken::Shortcut(other) => {
                            ShortcutRefusal::Taken(format!("Used by {}", other.label()).into())
                        }
                    })
                };
                let changed = !shortcut.is_default(overrides);
                let reset = changed.then(|| {
                    reset_button(shortcut, shortcut.label(), move |window, cx| {
                        record(shortcut.default_keystroke(), window, cx).ok();
                    })
                });
                let field = ShortcutField::new(
                    SharedString::from(format!("{shortcut:?}")),
                    shortcut.label(),
                    keys,
                )
                .on_change(record);
                section.row(Row::new(
                    shortcut.label(),
                    None,
                    h_flex().gap(layout.space(1.0)).children(reset).child(field),
                ))
            })
    }

    fn results(&self, query: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut found = Vec::new();
        for pane in Pane::ALL {
            for section in self.blocks(pane, true, cx) {
                let heading: SharedString =
                    match section.title.as_ref().or(section.search_title.as_ref()) {
                        Some(title) => format!("{} · {title}", pane.label()).into(),
                        None => pane.label().into(),
                    };
                let whole = contains(&heading, query);
                let rows: Vec<Row> = section
                    .rows
                    .into_iter()
                    .filter(|row| whole || row.matches(query))
                    .collect();
                if !rows.is_empty() {
                    let section = Section {
                        title: Some(heading),
                        search_title: None,
                        heading: None,
                        header_end: section.header_end,
                        rows,
                    };
                    found.push(section.into_group().into_any_element());
                }
            }
        }
        if found.is_empty() {
            found.push(
                Empty::new("No settings match", "Try a different search.").into_any_element(),
            );
        }
        found
    }

    fn reset(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.resetting = None;
        change(cx, |settings| settings.reset(pane));
        if pane == Pane::Appearance {
            for (input, size) in [
                (&self.text_size, TextSize::default().0),
                (&self.mono_size, MonoSize::default().0),
            ] {
                input.update(cx, |input, cx| input.set_text(size.to_string(), cx));
            }
        }
        cx.notify();
    }

    fn reset_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let pane = self.resetting.unwrap_or(self.pane);
        let closing = cx.weak_entity();
        Dialog::new(
            "reset-page",
            self.resetting.is_some(),
            format!("Reset {}?", pane.label().to_lowercase()),
        )
        .alert()
        .description(pane.reset_description())
        .action(
            Button::new("reset-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                this.resetting = None;
                cx.notify();
            })),
        )
        .action(
            Button::new("reset-accept", "Reset")
                .variant(ButtonVariant::Danger)
                .on_click(cx.listener(move |this, _, _, cx| this.reset(pane, cx))),
        )
        .on_close(move |_, cx| {
            let _ = closing.update(cx, |this, cx| {
                this.resetting = None;
                cx.notify();
            });
        })
    }

    fn pair(&mut self, cx: &mut Context<Self>) {
        self.pairing = remote::invite(cx).map(|invite| Pairing {
            code: invite
                .tailscale()
                .then(|| QrCode::new("Pairing link", &invite.link))
                .flatten(),
            invite,
            closed: false,
        });
        cx.notify();
    }

    fn open_pairing_here(&mut self, cx: &mut Context<Self>) {
        if let Some(here) = remote::invite_here(cx) {
            cx.open_url(&here.link);
        }
        self.close_pairing(cx);
    }

    fn close_pairing(&mut self, cx: &mut Context<Self>) {
        if let Some(pairing) = &mut self.pairing {
            pairing.closed = true;
            cx.notify();
        }
    }

    fn pair_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let pairing = self.pairing.as_ref();
        let open =
            pairing.is_some_and(|pairing| !pairing.closed && remote::waiting(&pairing.invite, cx));
        let link = pairing
            .map(|pairing| pairing.invite.link.clone())
            .unwrap_or_default();
        let code = pairing.and_then(|pairing| pairing.code.clone());
        let closing = cx.weak_entity();
        let theme = cx.theme();
        let (title, description) = if code.is_some() {
            (
                "Pair a device",
                "Scan the code with your phone or copy the link.",
            )
        } else {
            ("Pair a browser", "Open the link in a browser on this Mac.")
        };
        Dialog::new("pair-device", open, title)
            .description(description)
            .body(
                v_flex()
                    .gap(theme.space(3.0))
                    .children(code.map(|code| h_flex().justify_center().child(code)))
                    .child(
                        div()
                            .w_full()
                            .font_family(theme.mono_family.clone())
                            .text_size(theme.typography.mono)
                            .text_color(theme.muted_foreground)
                            .child(link.clone()),
                    ),
            )
            .action(
                Button::new("copy-pairing-link", "Copy link").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()));
                }),
            )
            .action(
                Button::new("open-pairing-link", "Open on this Mac")
                    .on_click(cx.listener(|this, _, _, cx| this.open_pairing_here(cx))),
            )
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| this.close_pairing(cx));
            })
    }

    fn show(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            if !search.text().is_empty() {
                search.set_text("", cx);
            }
        });
        if self.pane != pane {
            self.pane = pane;
            cx.notify();
        }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = cx.theme().layout;
        let query = self.search.read(cx).text().trim().to_lowercase();
        let scroll = if query.is_empty() {
            &self.page_scrolls[self.pane as usize]
        } else {
            &self.search_scroll
        };
        mira_ui::nav::set_scroll_root(scroll, window, cx);
        let groups: Vec<AnyElement> = if query.is_empty() {
            self.blocks(self.pane, self.advanced, cx)
                .into_iter()
                .map(|section| section.into_group().into_any_element())
                .collect()
        } else {
            self.results(&query, cx)
        };
        let this = cx.weak_entity();
        let tabs = Tabs::new(
            "settings-pane",
            "Settings sections",
            Pane::ALL.len(),
            |index| Tab::new(Pane::ALL[index].label()),
        )
        .page_sidebar()
        .selected(if query.is_empty() {
            Pane::ALL
                .iter()
                .position(|&pane| pane == self.pane)
                .unwrap_or(0)
        } else {
            usize::MAX
        })
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| this.show(Pane::ALL[index], cx));
        });
        let changed = self.pane.changed(&cx.global::<Store>().settings);
        let reset_dialog = self.reset_dialog(cx);
        let pair_dialog = self.pair_dialog(cx);
        let confirm_reset = cx.listener(|this, _, _, cx| {
            this.resetting = Some(this.pane);
            cx.notify();
        });
        let theme = cx.theme();
        let title = if query.is_empty() {
            self.pane.label()
        } else {
            "Results"
        };
        let header = h_flex()
            .flex_none()
            .pt(layout.space(4.0))
            .w_full()
            .max_w(px(600.0))
            .mx_auto()
            .px(layout.space(7.0))
            .justify_between()
            .child(
                div()
                    .id("page-heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(title)
                    .text_heading(theme.typography)
                    .child(title),
            )
            .when(query.is_empty() && self.pane.resets(), |header| {
                header.child(
                    Button::new("reset-page", "Reset to defaults…")
                        .variant(ButtonVariant::Ghost)
                        .size(Size::Small)
                        .mr(-layout.space(2.0))
                        .disabled(!changed)
                        .on_click(confirm_reset),
                )
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(theme)
            .key_context(FOCUS_SCOPE)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .on_action(Find::in_search(&self.search))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::quit::Overlay)
            .child(reset_dialog)
            .child(pair_dialog)
            .child(
                window_bar(window, cx)
                    .child(bar_title("Settings", cx))
                    .child(drag_area().flex_1().h_full()),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(
                        theme
                            .sidebar_pane()
                            .h_full()
                            .child(
                                div()
                                    .flex_none()
                                    .p(layout.space(2.0))
                                    .child(self.search.clone()),
                            )
                            .child(tabs)
                            .child(div().flex_1())
                            .child(crate::updates::footer(cx)),
                    )
                    .child(
                        v_flex().flex_1().min_w_0().child(header).child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    div()
                                        .id("settings")
                                        .size_full()
                                        .max_w(px(600.0))
                                        .mx_auto()
                                        .overflow_y_scroll()
                                        .track_scroll(scroll)
                                        .flex()
                                        .flex_col()
                                        .gap(layout.space(8.0))
                                        .px(layout.space(7.0))
                                        .pt(layout.space(4.0))
                                        .pb(layout.space(4.0))
                                        .children(groups),
                                )
                                .when(scroll.offset().y < px(0.0), |pane| {
                                    pane.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .right_0()
                                            .h(layout.space(6.0))
                                            .bg(linear_gradient(
                                                180.0,
                                                linear_color_stop(theme.background, 0.0),
                                                linear_color_stop(
                                                    theme.background.opacity(0.0),
                                                    1.0,
                                                ),
                                            )),
                                    )
                                })
                                .child(Scrollbar::new("settings-scrollbar", scroll.clone())),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[gpui::test]
    fn locating_a_script_folder_keeps_its_place_without_duplicates(cx: &mut gpui::TestAppContext) {
        let dir = crate::storyboard::scratch("locate-script-folder");
        let path = dir.join("settings.json");
        let usb = Path::new("/Volumes/USB/bots");
        let moved = Path::new("/Volumes/Backup/bots");
        let other = Path::new("/Users/me/scripts");
        cx.update(|cx| {
            init(path.clone(), |_| {}, cx);
            add_script_folder(usb.into(), cx);
            add_script_folder(other.into(), cx);
            fs::remove_file(&path).unwrap();

            replace_script_folder(usb, usb.into(), cx);
            assert_eq!(script_folders(cx), [usb, other]);
            assert!(!path.exists());

            replace_script_folder(usb, moved.into(), cx);
            assert_eq!(script_folders(cx), [moved, other]);

            replace_script_folder(moved, other.into(), cx);
            assert_eq!(script_folders(cx), [other]);
            assert_eq!(Settings::load(&path).unwrap().script_folders, [other]);
        });
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_default_to_the_system_appearance_and_arrow_cursors_and_survive_restarts() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let path = std::env::temp_dir().join(format!(
            "mira-settings-{:x}.json",
            u64::from_ne_bytes(random)
        ));
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        assert_eq!(Settings::default().appearance, Appearance::System);
        assert!(!Settings::default().pointer_cursors);
        assert!(!Settings::default().font_smoothing);
        assert_eq!(Settings::default().start, Start::Client);
        assert_eq!(Settings::default().quit_shortcut, QuitShortcut::Hold);
        assert!(!Settings::default().skip_close_confirmation);
        assert!(!Settings::default().hide_sidebar);
        assert!(!Settings::default().skip_update_checks);
        assert!(!Settings::default().separate_aqw_settings);
        assert!(!Settings::default().remote_access);
        assert!(!Settings::default().tailscale);
        let chosen = Settings {
            start: Start::Manager,
            quit_shortcut: QuitShortcut::DoublePress,
            skip_close_confirmation: true,
            hide_sidebar: true,
            tab_rows: TabRows::default()
                .moved(TabFact::Time, TabLine::Name, 0)
                .moved(TabFact::Server, TabLine::Third, 0),
            tab_height: TabHeight::Same,
            appearance: Appearance::Dark,
            pointer_cursors: true,
            font_smoothing: true,
            font: Some("Menlo".into()),
            mono_font: Some("Courier".into()),
            text_size: FontSize(15),
            mono_size: FontSize(12),
            colors: Colors {
                light: BTreeMap::new(),
                dark: BTreeMap::from([(ColorToken::Accent, Hex(parse_hex("#3B82F6").unwrap()))]),
            },
            script_folders: vec![PathBuf::from("/Volumes/USB/bots")],
            skip_shop_warning: true,
            skip_update_checks: true,
            update_channel: Some(Channel::Nightly),
            separate_aqw_settings: true,
            hidden_recent_scripts: vec![PathBuf::from("/Volumes/USB/bots/old.ts")],
            start_replacements: true,
            collapsed_sources: CollapsedSources {
                folders: true,
                packages: false,
            },
            player: Player {
                smooth_motion: true,
                performance_stats: false,
            },
            remote_access: true,
            tailscale: true,
            extras: Extras::default().toggled(crate::ruffle::extras::Extra::ChatRecall),
            shortcuts: Overrides::from([(Shortcut::Bank, None)]),
        };
        chosen.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), chosen);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["quitShortcut"], "doublePress");
        assert_eq!(saved["colors"]["dark"]["accent"], "#3B82F6");
        assert_eq!(saved["textSize"], 15);
        assert_eq!(saved["separateAqwSettings"], true);
        assert_eq!(saved["collapsedSources"]["folders"], true);
        assert_eq!(saved["player"]["smoothMotion"], true);
        assert_eq!(saved["remoteAccess"], true);
        assert_eq!(saved["tailscale"], true);
        assert_eq!(saved["extras"]["chatRecall"], true);
        assert_eq!(saved["extras"]["copyMenus"], false);
        assert_eq!(saved["updateChannel"], "nightly");
        Settings {
            start: Start::Manager,
            ..Settings::default()
        }
        .save(&path)
        .unwrap();
        assert_eq!(
            Settings::load(&path).unwrap().update_channel,
            None,
            "saving another setting leaves the channel following the running build"
        );
        assert_eq!(
            serde_json::from_str::<Settings>(r#"{"textSize":40}"#)
                .unwrap()
                .text_size,
            FontSize(16),
            "a size outside the offered range is clamped instead of discarding the file"
        );
        let theme = chosen.theme(Variant::Dark);
        assert_eq!(theme.font_family.as_ref(), "Menlo");
        assert_eq!(theme.mono_family.as_ref(), "Courier");
        assert_eq!(theme.typography.mono, px(12.0));
        assert_eq!(TextSize::parse("16"), Some(FontSize(16)));
        assert_eq!(TextSize::parse("17"), None);
        assert_eq!(TextSize::parse(""), None);
        assert_eq!(theme.typography.body, px(15.0));
        fs::write(&path, r#"{"appearance":"light"}"#).unwrap();
        assert_eq!(
            Settings::load(&path).unwrap(),
            Settings {
                appearance: Appearance::Light,
                ..Settings::default()
            }
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_tab_layout_keeps_every_fact_once_in_the_order_it_was_dropped() {
        use TabFact::{Activity, Queue, Script, Server, Status, Time};
        use TabLine::{Hidden, Name, Second, Third};
        let on = |rows: TabRows, line| rows.on(line).collect::<Vec<_>>();
        let rows = TabRows::default();
        assert_eq!(on(rows, Name), [Status]);
        assert_eq!(on(rows, Second), [Script, Time]);
        assert_eq!(on(rows, Hidden), [Server, Queue]);
        assert_eq!(on(rows, Third), [Activity]);
        assert_eq!(rows.below_name().collect::<Vec<_>>(), [Second, Third]);

        let moved = rows.moved(Server, Second, 1).moved(Status, Third, 0);
        assert_eq!(on(moved, Name), []);
        assert_eq!(on(moved, Second), [Script, Server, Time]);
        assert_eq!(on(moved, Third), [Status, Activity]);
        assert_eq!(moved.below_name().collect::<Vec<_>>(), [Second, Third]);
        assert_eq!(
            on(moved.moved(Time, Second, 0), Second),
            [Time, Script, Server]
        );
        assert_eq!(
            moved.moved(Script, Name, 0),
            moved,
            "the name line has no room"
        );
        assert_eq!(
            rows.moved(Status, Third, 0).moved(Status, Name, 0),
            rows,
            "a fact put back leaves the layout it started from"
        );

        let saved = serde_json::to_string(&moved).unwrap();
        assert_eq!(serde_json::from_str::<TabRows>(&saved).unwrap(), moved);
        let partial: TabRows =
            serde_json::from_str(r#"[["time","name"],["script","name"],["time","third"]]"#)
                .unwrap();
        assert_eq!(on(partial, Name), [Time, Status]);
        assert_eq!(on(partial, Second), [Script]);
        assert_eq!(on(partial, Hidden), [Activity, Server, Queue]);
        assert_eq!(on(partial, Third), []);
        assert_eq!(
            rows.without_activity().below_name().collect::<Vec<_>>(),
            [Second]
        );
        assert_eq!(
            moved.without_activity().below_name().collect::<Vec<_>>(),
            [Second, Third]
        );
    }

    #[test]
    fn older_tab_layouts_load_without_writing_new_facts_to_the_old_key() {
        use TabFact::{Queue, Script, Server, Status, Time};
        use TabLine::{Hidden, Name, Second};
        let previous = vec![
            (Status, Name),
            (Script, Second),
            (Time, Second),
            (Server, Hidden),
            (Queue, Hidden),
        ];
        let saved = serde_json::json!({"tabRows": previous, "hideSidebar": true});
        let settings: Settings = serde_json::from_value(saved).unwrap();
        assert_eq!(settings.tab_rows, TabRows::default());
        let saved = serde_json::to_value(settings).unwrap();
        assert!(
            saved.get("tabRows").is_none(),
            "older clients reject the new fact"
        );
        assert_eq!(saved["hideSidebar"], true);
    }

    #[test]
    fn a_custom_color_paints_only_its_variant_and_picking_the_default_clears_it() {
        let blue = parse_hex("#1D4ED8").unwrap();
        let mut settings = Settings::default();
        settings.set_color(Variant::Dark, ColorToken::Accent, blue);
        assert_eq!(to_hex(settings.theme(Variant::Dark).primary), "#1D4ED8");
        assert_eq!(
            to_hex(settings.theme(Variant::Dark).primary_foreground),
            "#FAFAFA"
        );
        assert_eq!(
            to_hex(settings.theme(Variant::Light).primary),
            to_hex(Theme::light().primary)
        );
        settings.set_color(Variant::Dark, ColorToken::Accent, Theme::dark().primary);
        assert_eq!(settings.colors, Colors::default());
        let navy = parse_hex("#101830").unwrap();
        settings.set_color(Variant::Dark, ColorToken::Background, navy);
        let card = settings.theme(Variant::Dark).card;
        settings.set_color(Variant::Dark, ColorToken::Card, card);
        assert_eq!(
            settings.colors.dark.keys().collect::<Vec<_>>(),
            [&ColorToken::Background],
            "a card that matches what the background derives isn't an override"
        );
        assert!(
            serde_json::from_str::<Settings>(r#"{"colors":{"dark":{"primary":"blue"}}}"#).is_err()
        );
        let saved: Settings =
            serde_json::from_str(r##"{"colors":{"dark":{"sidebar":"#101010"}}}"##).unwrap();
        assert_eq!(
            saved.colors.dark.keys().collect::<Vec<_>>(),
            [&ColorToken::Frame]
        );
    }

    #[gpui::test]
    fn typing_a_size_applies_it_and_resetting_restores_the_default(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "mira-settings-size-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        cx.update(|cx| {
            mira_ui::init(cx);
            init(path.clone(), |_| {}, cx);
            packages::init(
                std::env::temp_dir().join("mira-settings-size-packages"),
                std::env::temp_dir().join("mira-settings-size-skua"),
                std::env::temp_dir().join("mira-settings-size-token"),
                cx,
            );
        });
        let (view, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
        let size = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| cx.global::<Store>().settings.text_size)
        };
        let input = cx.update(|_, cx| view.read(cx).text_size.clone());
        cx.update(|_, cx| input.update(cx, |input, cx| input.set_text("15", cx)));
        cx.run_until_parked();
        assert_eq!(size(cx), FontSize(15));
        cx.update(|_, cx| input.update(cx, |input, cx| input.set_text("40", cx)));
        cx.run_until_parked();
        assert_eq!(size(cx), FontSize(15), "an out-of-range size isn't applied");
        cx.update(|window, cx| reset_size(&input, TextSize::default().0)(window, cx));
        cx.run_until_parked();
        assert_eq!(size(cx), TextSize::default());
        assert_eq!(cx.update(|_, cx| input.read(cx).text().to_owned()), "13");
        fs::remove_file(path).ok();
    }

    #[gpui::test]
    fn returning_to_a_settings_page_restores_its_scroll_position(cx: &mut gpui::TestAppContext) {
        let dir = crate::storyboard::scratch("settings-page-scroll");
        cx.update(|cx| {
            mira_ui::init(cx);
            init(dir.join("settings.json"), |_| {}, cx);
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("github-token"),
                cx,
            );
        });
        let (settings, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            SettingsWindow::new(cx)
        });
        settings.update(cx, |settings, cx| {
            settings.show(Pane::Shortcuts, cx);
            settings.page_scrolls[Pane::Shortcuts as usize].set_offset(point(px(0.0), px(-180.0)));
        });
        cx.run_until_parked();
        let offset = |cx: &mut gpui::VisualTestContext| {
            settings.read_with(cx, |settings, _| {
                settings.page_scrolls[settings.pane as usize].offset().y
            })
        };
        let scrolled = offset(cx);
        assert!(scrolled < px(0.0));

        settings.update(cx, |settings, cx| settings.show(Pane::General, cx));
        cx.run_until_parked();
        assert_eq!(offset(cx), px(0.0));
        settings.update(cx, |settings, cx| settings.show(Pane::Shortcuts, cx));
        cx.run_until_parked();
        assert_eq!(offset(cx), scrolled);

        let search = settings.read_with(cx, |settings, _| settings.search.clone());
        for query in ["font", ""] {
            search.update(cx, |input, cx| input.set_text(query, cx));
            cx.run_until_parked();
        }
        assert_eq!(offset(cx), scrolled);
        fs::remove_dir_all(dir).ok();
    }

    #[gpui::test]
    fn resetting_a_page_restores_only_that_pages_settings(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "mira-settings-reset-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        let chosen = Settings {
            start: Start::Manager,
            appearance: Appearance::Dark,
            pointer_cursors: true,
            font_smoothing: true,
            font: Some("Menlo".into()),
            mono_font: Some("Courier".into()),
            text_size: FontSize(15),
            mono_size: FontSize(12),
            colors: Colors {
                light: BTreeMap::new(),
                dark: BTreeMap::from([(ColorToken::Accent, Hex(parse_hex("#3B82F6").unwrap()))]),
            },
            script_folders: vec![PathBuf::from("/Volumes/USB/bots")],
            shortcuts: Overrides::from([(Shortcut::Bank, Some("cmd-k".into()))]),
            ..Settings::default()
        };
        chosen.save(&path).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            init(path.clone(), |_| {}, cx);
            packages::init(
                std::env::temp_dir().join("mira-settings-reset-packages"),
                std::env::temp_dir().join("mira-settings-reset-skua"),
                std::env::temp_dir().join("mira-settings-reset-token"),
                cx,
            );
        });
        let (view, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
        let settings = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| cx.global::<Store>().settings.clone())
        };
        assert!(Pane::Appearance.changed(&settings(cx)));
        assert!(!Pane::General.changed(&settings(cx)));

        view.update(cx, |this, cx| this.reset(Pane::Appearance, cx));
        cx.run_until_parked();
        let expected = Settings {
            start: Start::Manager,
            script_folders: chosen.script_folders.clone(),
            shortcuts: chosen.shortcuts.clone(),
            ..Settings::default()
        };
        assert_eq!(settings(cx), expected);
        assert_eq!(Settings::load(&path).unwrap(), expected);
        let field = |input: fn(&SettingsWindow) -> &Entity<Input>,
                     cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| input(view.read(cx)).read(cx).text().to_owned())
        };
        assert_eq!(field(|this| &this.text_size, cx), "13");
        assert_eq!(field(|this| &this.mono_size, cx), "11");
        assert!(!Pane::Appearance.changed(&settings(cx)));
        assert!(Pane::Shortcuts.changed(&settings(cx)));

        view.update(cx, |this, cx| {
            this.pane = Pane::Shortcuts;
            cx.notify();
        });
        cx.run_until_parked();
        let root = cx.update(|_, cx| view.read(cx).focus.clone());
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&root, cx);
        });
        cx.simulate_keystrokes("tab tab tab");
        cx.run_until_parked();
        let button = cx.update(|window, cx| window.focused(cx)).unwrap();
        view.update(cx, |this, cx| {
            this.resetting = Some(Pane::Shortcuts);
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |this, cx| this.reset(Pane::Shortcuts, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert!(
            cx.update(|window, cx| window.focused(cx).is_some_and(|focus| focus != button)),
            "Tab moves on once the reset button is disabled"
        );
        assert_eq!(
            settings(cx),
            Settings {
                shortcuts: Overrides::new(),
                ..expected
            }
        );
        assert!(!Pane::Shortcuts.changed(&settings(cx)));
        fs::remove_file(path).ok();
    }

    #[gpui::test]
    fn quit_shortcut_select_applies_and_saves_the_chosen_mode(cx: &mut gpui::TestAppContext) {
        let dir = crate::storyboard::scratch("quit-shortcut-setting");
        let path = dir.join("settings.json");
        cx.update(|cx| {
            mira_ui::init(cx);
            init(path.clone(), |_| {}, cx);
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("token"),
                cx,
            );
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            let settings = SettingsWindow::new(cx);
            window.activate_window();
            window.focus(&settings.focus, cx);
            settings
        });
        cx.simulate_keystrokes("tab tab tab tab space down escape");
        assert_eq!(cx.update(|_, cx| quit_shortcut(cx)), QuitShortcut::Hold);
        for (choice, expected) in [
            ("space end enter", QuitShortcut::DoublePress),
            ("space home enter", QuitShortcut::Direct),
        ] {
            cx.simulate_keystrokes(choice);
            assert_eq!(cx.update(|_, cx| quit_shortcut(cx)), expected);
            assert_eq!(Settings::load(&path).unwrap().quit_shortcut, expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn a_recorded_shortcut_is_saved_and_bound_and_a_taken_one_is_not(
        cx: &mut gpui::TestAppContext,
    ) {
        let path = std::env::temp_dir().join(format!(
            "mira-settings-shortcut-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        cx.update(|cx| {
            init(path.clone(), crate::shortcuts::apply, cx);
            crate::shortcuts::apply(cx);
            let keys = |keys: &'static str| Some(Keystroke::parse(keys).unwrap());
            set_shortcut(Shortcut::Bank, keys("cmd-k"), cx).unwrap();
            assert_eq!(
                crate::shortcuts::keys_for(&crate::ruffle_view::OpenBank, cx).as_deref(),
                Some("⌘K")
            );
            assert!(set_shortcut(Shortcut::StartStopScript, keys("cmd-,"), cx).is_err());
            assert_eq!(Shortcut::StartStopScript.keys(shortcuts(cx)), Some("cmd-r"));
        });
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["shortcuts"]["bank"], "cmd-k");
        assert_eq!(saved["shortcuts"]["startStopScript"], "cmd-r");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn opening_writes_the_full_settings_and_moves_an_unreadable_file_aside() {
        let folder = crate::storyboard::scratch("settings-open");
        let path = folder.join("settings.json");
        assert_eq!(
            *Store::open(path.clone(), |_| {}).settings,
            Settings::default()
        );
        let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written["shortcuts"].as_object().unwrap().len(),
            Shortcut::ALL.len()
        );
        assert_eq!(written["shortcuts"]["loadScript"], "cmd-o");

        fs::write(&path, r#"{"appearance":"dark"}"#).unwrap();
        Store::open(path.clone(), |_| {});
        let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["appearance"], "dark");
        assert_eq!(written["shortcuts"]["bank"], "cmd-b");

        fs::write(&path, "{ not json").unwrap();
        assert_eq!(
            *Store::open(path.clone(), |_| {}).settings,
            Settings::default()
        );
        assert!(data_file::backed_up(&folder, "{ not json"));
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_no_op_after_startup_preserves_settings_that_could_not_be_read_or_backed_up(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = crate::storyboard::scratch("settings-unreadable");
        let path = folder.join("settings.json");
        let original = r#"{"appearance":"dark"}"#;
        fs::write(&path, original).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        cx.update(|cx| {
            init(path.clone(), |_| {}, cx);
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            set_sidebar(true, cx);
            assert_eq!(fs::read_to_string(&path).unwrap(), original);

            set_sidebar(false, cx);
            assert!(Settings::load(&path).unwrap().hide_sidebar);
            assert!(data_file::backed_up(&folder, original));
        });
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_failed_startup_write_retries_the_loaded_settings(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("settings-rewrite");
        let path = folder.join("settings.json");
        let blocked = folder.join("settings.json.tmp");
        fs::write(&path, r#"{"appearance":"dark"}"#).unwrap();
        fs::create_dir(&blocked).unwrap();
        cx.update(|cx| {
            init(path.clone(), |_| {}, cx);
            fs::remove_dir(blocked).unwrap();
            set_sidebar(true, cx);
        });
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["appearance"], "dark");
        assert_eq!(saved["shortcuts"]["bank"], "cmd-b");
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn retrying_unsaved_settings_does_not_reapply_them(cx: &mut gpui::TestAppContext) {
        struct Changes(usize);
        impl Global for Changes {}

        let folder = crate::storyboard::scratch("settings-retry");
        let path = folder.join("settings.json");
        cx.update(|cx| {
            cx.set_global(Changes(0));
            init(path.clone(), |cx| cx.global_mut::<Changes>().0 += 1, cx);
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            set_sidebar(false, cx);
            set_confirm_close(false, cx);
            assert!(!sidebar(cx));
            assert!(!confirm_close(cx));
            assert_eq!(cx.global::<Changes>().0, 2);
            assert!(path.is_dir());

            fs::remove_dir(&path).unwrap();
            set_sidebar(false, cx);
            let saved = Settings::load(&path).unwrap();
            assert!(saved.hide_sidebar);
            assert!(saved.skip_close_confirmation);
            assert_eq!(cx.global::<Changes>().0, 2);

            fs::remove_file(&path).unwrap();
            set_sidebar(false, cx);
            assert!(!path.exists());
            assert_eq!(cx.global::<Changes>().0, 2);
        });
        fs::remove_dir_all(folder).unwrap();
    }

    fn update_states() -> Vec<(&'static str, crate::updates::Updates)> {
        use crate::updates::Updates;
        use semver::Version;
        let next = Version::new(0, 2, 0);
        let error = || Some("Couldn’t download Mira 0.2.0: GitHub took too long to answer".into());
        vec![
            ("idle", Updates::Idle),
            ("checking", Updates::Checking),
            ("current", Updates::Current(std::time::Instant::now())),
            ("available", Updates::available_preview(next.clone(), None)),
            (
                "download-failed",
                Updates::available_preview(next.clone(), error()),
            ),
            (
                "downloading",
                Updates::downloading_preview(next.clone(), 0.4),
            ),
            ("ready", Updates::ready_preview(next.clone())),
            ("restarting", Updates::Restarting(next)),
            (
                "failed",
                Updates::Failed(
                    "Couldn’t check GitHub for updates: GitHub took too long to answer".into(),
                ),
            ),
            ("unavailable", Updates::Unavailable(None)),
        ]
    }

    #[gpui::test]
    fn the_update_footer_keeps_its_place_in_every_state(cx: &mut gpui::TestAppContext) {
        let dir = crate::storyboard::scratch("update-footer-layout");
        cx.update(|cx| {
            mira_ui::init(cx);
            init(dir.join("settings.json"), |_| {}, cx);
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("token"),
                cx,
            );
            cx.set_global(crate::updates::Updates::Idle);
        });
        let (_, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
        cx.run_until_parked();
        let bounds = |cx: &mut gpui::VisualTestContext| {
            let footer = cx.debug_bounds("settings-update-footer").unwrap();
            let version = cx.debug_bounds("settings-update-version").unwrap();
            (footer, version.origin, version.size.height)
        };
        let idle = bounds(cx);
        for (name, state) in update_states() {
            cx.update(|_, cx| cx.set_global(state));
            cx.run_until_parked();
            assert_eq!(bounds(cx), idle, "{name}");
        }
    }

    #[test]
    fn snapshot_settings_updates() {
        for (state, _) in update_states() {
            let name = format!("settings-update-{state}");
            mira_ui::snapshot(
                &name,
                size(px(SETTINGS_WIDTH), px(SETTINGS_MIN_HEIGHT)),
                move |_, cx| {
                    cx.set_global(Store {
                        path: PathBuf::new(),
                        settings: Preferences::default(),
                        on_change: |_| {},
                    });
                    let found = update_states().into_iter().find(|(s, _)| *s == state);
                    cx.set_global(found.unwrap().1);
                    let dir = crate::storyboard::scratch(&format!("settings-update-{state}"));
                    packages::init(
                        dir.join("packages"),
                        dir.join("skua"),
                        dir.join("token"),
                        cx,
                    );
                    cx.new(SettingsWindow::new)
                },
            );
        }
    }

    #[test]
    fn snapshot_settings_remote_access() {
        let tailscale = "https://studio.example.ts.net:8443";
        let connected = || Some(remote::Reach::Connected(tailscale.into()));
        let devices = [
            ("Safari on iPhone", tailscale, 0),
            ("Chrome on Mac", remote::LOOPBACK, 3),
        ];
        let no_https = Some(remote::Reach::Failed(
            "Turn on MagicDNS and HTTPS certificates at login.tailscale.com/admin/dns.".into(),
        ));
        for (name, reach, paired, unsaved, pairing) in [
            (
                "settings-remote-access-off",
                None,
                &[][..],
                Some("Permission denied (os error 13)"),
                false,
            ),
            (
                "settings-remote-access-local",
                Some(remote::Reach::Off),
                &[][..],
                None,
                false,
            ),
            (
                "settings-remote-access",
                connected(),
                &devices[..],
                None,
                false,
            ),
            (
                "settings-remote-access-no-https",
                no_https,
                &[][..],
                None,
                false,
            ),
            (
                "settings-pair-device",
                connected(),
                &devices[..],
                None,
                true,
            ),
            (
                "settings-pair-browser",
                Some(remote::Reach::Off),
                &[][..],
                None,
                true,
            ),
        ] {
            let dir = crate::storyboard::scratch(name);
            mira_ui::snapshot(
                name,
                size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
                move |_, cx| {
                    cx.set_global(Store {
                        path: PathBuf::new(),
                        settings: Settings {
                            remote_access: reach.is_some(),
                            tailscale: reach
                                .as_ref()
                                .is_some_and(|reach| *reach != remote::Reach::Off),
                            ..Settings::default()
                        }
                        .into(),
                        on_change: |_| {},
                    });
                    packages::init(
                        dir.join("packages"),
                        dir.join("skua"),
                        dir.join("token"),
                        cx,
                    );
                    remote::fake(&dir, paired, reach.clone(), unsaved, cx);
                    let window = cx.new(SettingsWindow::new);
                    window.update(cx, |window, cx| {
                        window.show(Pane::Remote, cx);
                        if pairing {
                            window.pair(cx);
                        }
                    });
                    window
                },
            );
        }
    }

    #[gpui::test]
    fn open_on_this_mac_pairs_over_loopback_while_tailscale_is_connected(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = crate::storyboard::scratch("settings-pair-here");
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_global(Store {
                path: PathBuf::new(),
                settings: Settings {
                    remote_access: true,
                    tailscale: true,
                    ..Settings::default()
                }
                .into(),
                on_change: |_| {},
            });
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("token"),
                cx,
            );
            let tailscale = "https://studio.example.ts.net:8443";
            remote::fake(
                &dir,
                &[],
                Some(remote::Reach::Connected(tailscale.into())),
                None,
                cx,
            );
        });
        let (view, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
        view.update(cx, |this, cx| {
            this.pair(cx);
            this.open_pairing_here(cx);
        });

        let opened = cx.opened_url().unwrap();
        assert!(
            opened.starts_with(&format!("{}/pair#", remote::LOOPBACK)),
            "{opened}"
        );
        assert!(cx.update(|_, cx| remote::redeem(&opened, cx)));
    }

    #[gpui::test]
    fn turning_tailscale_off_ends_its_pairing_link_and_leaves_the_dashboard_and_its_links(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = crate::storyboard::scratch("settings-tailscale-switch");
        let tailscale = "https://studio.example.ts.net:8443";
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_global(Store {
                path: dir.join("settings.json"),
                settings: Settings {
                    remote_access: true,
                    tailscale: true,
                    ..Settings::default()
                }
                .into(),
                on_change: |_| {},
            });
            remote::fake(
                &dir,
                &[],
                Some(remote::Reach::Connected(tailscale.into())),
                None,
                cx,
            );
        });
        let link = cx.update(|cx| remote::invite(cx).unwrap());
        assert!(link.tailscale());

        cx.update(|cx| set_tailscale(false, cx));
        assert_eq!(cx.update(|cx| remote::reach(cx)), Some(remote::Reach::Off));
        assert_eq!(cx.update(|cx| remote::status(cx)), remote::Status::On);
        assert!(!cx.update(|cx| remote::redeem(&link.link, cx)));
        let local = cx.update(|cx| remote::invite(cx).unwrap());
        assert!(!local.tailscale());

        cx.update(|cx| set_tailscale(true, cx));
        assert_eq!(
            cx.update(|cx| remote::reach(cx)),
            Some(remote::Reach::Checking)
        );
        cx.update(|cx| set_tailscale(false, cx));
        assert!(cx.update(|cx| remote::redeem(&local.link, cx)));
    }

    fn launch_with_the_dashboard_on(dir: &Path, cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_global(Store {
                path: dir.join("settings.json"),
                settings: Settings {
                    remote_access: true,
                    ..Settings::default()
                }
                .into(),
                on_change: |_| {},
            });
            remote::init(
                dir.to_owned(),
                dir.join("scripts"),
                dir.join("accounts.json"),
                cx,
            );
        });
    }

    fn until(what: &str, cx: &mut gpui::TestAppContext, done: impl Fn(&App) -> bool) {
        for _ in 0..1000 {
            cx.run_until_parked();
            if cx.update(|cx| done(cx)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("timed out waiting until {what}");
    }

    fn pair(cx: &mut gpui::TestAppContext) {
        let link = cx.update(|cx| remote::invite(cx).unwrap());
        assert!(cx.update(|cx| remote::redeem(&link.link, cx)));
    }

    #[gpui::test]
    fn a_copy_of_mira_waiting_for_the_dashboard_takes_it_over_when_the_other_turns_it_off(
        first: &mut gpui::TestAppContext,
        second: &mut gpui::TestAppContext,
    ) {
        let dir = crate::storyboard::scratch("settings-remote-handoff");
        let on = |cx: &App| remote::status(cx) == remote::Status::On;
        let refused = |cx: &App| matches!(remote::status(cx), remote::Status::Failed(_));

        launch_with_the_dashboard_on(&dir, first);
        until("the first copy serves", first, on);
        pair(first);
        launch_with_the_dashboard_on(&dir, second);
        until("the second copy is refused", second, refused);
        assert!(second.update(|cx| remote::paired(cx).is_empty()));

        first.update(|cx| set_remote_access(false, cx));
        until("the second copy serves", second, on);
        assert_eq!(second.update(|cx| remote::paired(cx)).len(), 1);
        assert_eq!(first.update(|cx| remote::status(cx)), remote::Status::Off);

        pair(second);
        first.update(|cx| set_remote_access(true, cx));
        until("the first copy is refused", first, refused);
        second.update(|cx| set_remote_access(false, cx));
        until("the first copy serves again", first, on);
        assert_eq!(first.update(|cx| remote::paired(cx)).len(), 2);
    }

    #[gpui::test]
    fn a_copy_of_mira_waiting_for_the_dashboard_takes_it_over_when_the_other_quits(
        first: &mut gpui::TestAppContext,
        second: &mut gpui::TestAppContext,
    ) {
        let dir = crate::storyboard::scratch("settings-remote-quit");
        launch_with_the_dashboard_on(&dir, first);
        until("the first copy serves", first, |cx| {
            remote::status(cx) == remote::Status::On
        });
        launch_with_the_dashboard_on(&dir, second);
        until("the second copy is refused", second, |cx| {
            matches!(remote::status(cx), remote::Status::Failed(_))
        });

        first.update(|cx| cx.remove_global::<remote::Remote>());
        until("the second copy serves", second, |cx| {
            remote::status(cx) == remote::Status::On
        });
    }

    #[gpui::test]
    fn a_copy_of_mira_that_stopped_waiting_for_the_dashboard_leaves_it_for_the_next_one(
        first: &mut gpui::TestAppContext,
        second: &mut gpui::TestAppContext,
    ) {
        let dir = crate::storyboard::scratch("settings-remote-stopped-waiting");
        let on = |cx: &App| remote::status(cx) == remote::Status::On;
        launch_with_the_dashboard_on(&dir, first);
        until("the first copy serves", first, on);
        launch_with_the_dashboard_on(&dir, second);
        until("the second copy is refused", second, |cx| {
            matches!(remote::status(cx), remote::Status::Failed(_))
        });

        second.update(|cx| set_remote_access(false, cx));
        first.update(|cx| set_remote_access(false, cx));
        until("the first copy lets go", first, |cx| {
            remote::paired(cx).is_empty() && remote::unsaved(cx).is_none()
        });
        first.update(|cx| set_remote_access(true, cx));
        until("the first copy serves again", first, on);
        assert_eq!(second.update(|cx| remote::status(cx)), remote::Status::Off);
    }

    #[gpui::test]
    fn the_dashboard_keeps_its_devices_when_it_is_turned_off_and_on(cx: &mut gpui::TestAppContext) {
        let dir = crate::storyboard::scratch("settings-remote-off-and-on");
        launch_with_the_dashboard_on(&dir, cx);
        until("the dashboard serves", cx, |cx| {
            remote::status(cx) == remote::Status::On
        });
        pair(cx);

        cx.update(|cx| set_remote_access(false, cx));
        until("the devices are put away", cx, |cx| {
            remote::paired(cx).is_empty()
        });
        cx.update(|cx| set_remote_access(true, cx));
        until("the dashboard serves again", cx, |cx| {
            remote::status(cx) == remote::Status::On
        });
        assert_eq!(cx.update(|cx| remote::paired(cx)).len(), 1);
    }

    #[test]
    fn snapshot_settings_sidebar_hover() {
        let dir = crate::storyboard::scratch("settings-sidebar-hover");
        mira_ui::snapshot_with(
            "settings-sidebar-hover",
            size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
            |_, cx| {
                init(dir.join("settings.json"), |_| {}, cx);
                packages::init(
                    dir.join("packages"),
                    dir.join("skua"),
                    dir.join("token"),
                    cx,
                );
                cx.new(SettingsWindow::new)
            },
            |cx, owner| {
                for x in [90.0, 91.0] {
                    cx.capture_screenshot(owner).unwrap();
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(x), px(140.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
            },
        );
    }

    #[test]
    fn find_focuses_the_search_and_typing_replaces_the_query() {
        use gpui::Focusable as _;

        let dir = crate::storyboard::scratch("settings-find");
        mira_ui::snapshot_with(
            "settings-find",
            size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
            |window, cx| {
                init(dir.join("settings.json"), |_| {}, cx);
                packages::init(
                    dir.join("packages"),
                    dir.join("skua"),
                    dir.join("token"),
                    cx,
                );
                let settings = cx.new(SettingsWindow::new);
                let focus = settings.read(cx).focus.clone();
                window.focus(&focus, cx);
                settings
            },
            |cx, owner| {
                let press = |cx: &mut gpui::HeadlessAppContext, keys: &[&'static str]| {
                    for key in keys {
                        cx.update_window(owner, |_, window, cx| {
                            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                        })
                        .unwrap();
                        cx.run_until_parked();
                    }
                };
                let assert_query = |cx: &mut gpui::HeadlessAppContext, query| {
                    cx.update_window(owner, |root, window, cx| {
                        let settings = root.downcast::<SettingsWindow>().unwrap();
                        let search = settings.read(cx).search.read(cx);
                        assert!(search.focus_handle(cx).is_focused(window));
                        assert_eq!(search.text(), query);
                    })
                    .unwrap();
                };
                press(cx, &["cmd-f", "c", "o", "l", "d", "end"]);
                press(cx, &["cmd-f", "f", "o", "n", "t"]);
                assert_query(cx, "font");

                cx.update(|cx| cx.dispatch_action(&Find));
                cx.run_until_parked();
                press(cx, &["c", "o", "l", "o", "r"]);
                assert_query(cx, "color");
            },
        );
    }

    #[test]
    fn snapshot_settings_window() {
        let edited = Settings {
            appearance: Appearance::System,
            colors: Colors {
                light: BTreeMap::from([(ColorToken::Accent, Hex(parse_hex("#2563EB").unwrap()))]),
                dark: BTreeMap::from([
                    (ColorToken::Accent, Hex(parse_hex("#3B82F6").unwrap())),
                    (ColorToken::Background, Hex(parse_hex("#101830").unwrap())),
                ]),
            },
            shortcuts: Overrides::from([
                (Shortcut::Bank, Some("cmd-k".into())),
                (Shortcut::Packets, None),
            ]),
            ..Settings::default()
        };
        for (name, height, pane, settings, query) in [
            (
                "settings",
                SETTINGS_HEIGHT,
                Pane::General,
                Settings::default(),
                "",
            ),
            (
                "settings-confirmations",
                SETTINGS_MIN_HEIGHT,
                Pane::General,
                Settings::default(),
                "",
            ),
            (
                "settings-appearance",
                980.0,
                Pane::Appearance,
                edited.clone(),
                "",
            ),
            (
                "settings-appearance-light",
                SETTINGS_HEIGHT,
                Pane::Appearance,
                Settings {
                    appearance: Appearance::Light,
                    ..Settings::default()
                },
                "",
            ),
            (
                "settings-shortcuts",
                1300.0,
                Pane::Shortcuts,
                edited.clone(),
                "",
            ),
            (
                "settings-shortcuts-scrolled",
                SETTINGS_HEIGHT,
                Pane::Shortcuts,
                Settings::default(),
                "",
            ),
            (
                "settings-window-shortcuts",
                440.0,
                Pane::Shortcuts,
                edited.clone(),
                "Windows",
            ),
            (
                "settings-reset",
                SETTINGS_HEIGHT,
                Pane::Appearance,
                edited.clone(),
                "",
            ),
            (
                "settings-min",
                SETTINGS_MIN_HEIGHT,
                Pane::Appearance,
                Settings::default(),
                "",
            ),
            (
                "settings-nightly",
                SETTINGS_HEIGHT,
                Pane::General,
                Settings {
                    update_channel: Some(Channel::Nightly),
                    ..Settings::default()
                },
                "channel",
            ),
            (
                "settings-search",
                SETTINGS_HEIGHT,
                Pane::General,
                edited,
                "color",
            ),
        ] {
            let keys: &[&str] = if name == "settings-confirmations" {
                &["tab", "tab", "tab", "tab", "space"]
            } else {
                &[]
            };
            for written in mira_ui::snapshot_after(
                name,
                size(
                    px(
                        if matches!(name, "settings-min" | "settings-confirmations") {
                            SETTINGS_MIN_WIDTH
                        } else {
                            SETTINGS_WIDTH
                        },
                    ),
                    px(height),
                ),
                keys,
                move |window, cx| {
                    cx.set_global(Store {
                        path: PathBuf::new(),
                        settings: settings.clone().into(),
                        on_change: |_| {},
                    });
                    packages::init(
                        std::env::temp_dir().join("mira-settings-snapshot-packages"),
                        std::env::temp_dir().join("mira-settings-snapshot-skua"),
                        std::env::temp_dir().join("mira-settings-snapshot-token"),
                        cx,
                    );
                    cx.new(|cx| {
                        let mut settings = SettingsWindow::new(cx);
                        settings.pane = pane;
                        settings.advanced =
                            pane == Pane::Appearance && name != "settings-appearance-light";
                        settings.resetting = (name == "settings-reset").then_some(pane);
                        if name == "settings-shortcuts-scrolled" {
                            settings.page_scrolls[pane as usize]
                                .set_offset(point(px(0.0), px(-40.0)));
                        }
                        if !query.is_empty() {
                            settings
                                .search
                                .update(cx, |search, cx| search.set_text(query, cx));
                        }
                        window.focus(&settings.focus, cx);
                        settings
                    })
                },
            ) {
                assert!(written.exists(), "{} was not written", written.display());
            }
        }
    }

    #[test]
    fn snapshot_quit_overlay() {
        let dir = crate::storyboard::scratch("quit-overlay-snapshots");
        for (name, mode) in [
            ("quit-hold", QuitShortcut::Hold),
            ("quit-double-press", QuitShortcut::DoublePress),
        ] {
            mira_ui::snapshot_with(
                name,
                size(px(SETTINGS_WIDTH), px(SETTINGS_MIN_HEIGHT)),
                |window, cx| {
                    cx.set_global(Store {
                        path: dir.join("settings.json"),
                        settings: Settings {
                            quit_shortcut: mode,
                            ..Settings::default()
                        }
                        .into(),
                        on_change: |_| {},
                    });
                    packages::init(
                        dir.join("packages"),
                        dir.join("skua"),
                        dir.join("token"),
                        cx,
                    );
                    cx.new(|cx| {
                        let settings = SettingsWindow::new(cx);
                        window.focus(&settings.focus, cx);
                        settings
                    })
                },
                |cx, _| cx.update(crate::quit::tests::press_quit_shortcut),
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn snapshot_settings_with_large_text_in_another_font() {
        let settings = Settings {
            font: Some("Georgia".into()),
            text_size: FontSize(16),
            mono_size: FontSize(13),
            ..Settings::default()
        };
        let themed = settings.clone();
        for written in mira_ui::snapshot_with(
            "settings-text",
            size(px(SETTINGS_WIDTH), px(900.0)),
            move |window, cx| {
                cx.set_global(Store {
                    path: PathBuf::new(),
                    settings: settings.clone().into(),
                    on_change: |_| {},
                });
                packages::init(
                    std::env::temp_dir().join("mira-settings-snapshot-packages"),
                    std::env::temp_dir().join("mira-settings-snapshot-skua"),
                    std::env::temp_dir().join("mira-settings-snapshot-token"),
                    cx,
                );
                cx.new(|cx| {
                    let mut settings = SettingsWindow::new(cx);
                    settings.pane = Pane::Appearance;
                    settings.advanced = true;
                    window.focus(&settings.focus, cx);
                    settings
                })
            },
            move |cx, _| {
                cx.update(|cx| {
                    let dark = cx.theme().dark_mode;
                    let variant = if dark { Variant::Dark } else { Variant::Light };
                    cx.set_global(themed.theme(variant));
                });
            },
        ) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }
}
