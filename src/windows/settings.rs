use std::{rc::Rc, time::Duration};

use chrono::{DateTime, Local, NaiveDate};
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyBinding, Keystroke, Menu, MenuItem,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, actions, div, linear_color_stop, linear_gradient,
    point, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, ColorToken, FOCUS_SCOPE, StyledExt as _, Theme, Tone,
    components::{Disclosure, Empty, Group, ShortcutField, ShortcutRefusal, format_keystroke},
    h_flex,
    primitives::{
        Alert, Align, Button, ColorPicker, Dialog, DropdownMenu, Icon, Input, InputEvent,
        MenuItem as PopupItem, Numeric, QrCode, Radio, RadioGroup, Scrollbar, Select, Switch, Tab,
        Tabs, Toast,
        button::{Size, Variant as ButtonVariant},
        text_field::Find,
    },
    v_flex,
};

mod labs;
mod previews;

use super::{
    CloseSession, bar_title, drag_area,
    shortcuts::Category,
    single_window::{self, Spec},
    window_bar,
};
use crate::{
    accounts::account_settings,
    packages, remote,
    settings::{
        self, Channel, QuitShortcut, Settings, Shortcut, Start, Taken,
        save::{SaveProblemsChanged, SaveState},
        theme::{Appearance, FontSize, MonoSize, TextSize, Variant},
    },
    tabs::registry::TabRegistry,
};

actions!(
    settings,
    [
        OpenSettings,
        ToggleRedact,
        UseSystemAppearance,
        UseLightAppearance,
        UseDarkAppearance
    ]
);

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

impl Variant {
    const ALL: [Variant; 2] = [Variant::Light, Variant::Dark];

    fn label(self) -> &'static str {
        match self {
            Variant::Light => "Light",
            Variant::Dark => "Dark",
        }
    }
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

const SETTINGS_WIDTH: f32 = 720.0;
const SETTINGS_HEIGHT: f32 = 600.0;
const SETTINGS_MIN_WIDTH: f32 = 620.0;
const SETTINGS_MIN_HEIGHT: f32 = 400.0;

pub(crate) fn bind_actions(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-,", OpenSettings, None)]);
    cx.on_action(|_: &OpenSettings, cx| cx.defer(open));
    cx.on_action(|_: &ToggleRedact, cx| {
        settings::set_redact(!settings::redact(cx), cx);
    });
    cx.on_action(|_: &UseSystemAppearance, cx| settings::set_appearance(Appearance::System, cx));
    cx.on_action(|_: &UseLightAppearance, cx| settings::set_appearance(Appearance::Light, cx));
    cx.on_action(|_: &UseDarkAppearance, cx| settings::set_appearance(Appearance::Dark, cx));
}

pub(crate) fn appearance_menu(cx: &App) -> MenuItem {
    let chosen = settings::get(cx).appearance;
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

fn set_remote_access(on: bool, cx: &mut App) {
    if settings::set_remote_access(on, cx) {
        remote::sync(cx);
    }
}

fn set_tailscale(on: bool, cx: &mut App) {
    if settings::set_tailscale(on, cx) {
        remote::sync(cx);
    }
}

fn set_shortcut(shortcut: Shortcut, keys: Option<Keystroke>, cx: &mut App) -> Result<(), Taken> {
    let os = cx.platform_info().os;
    let mut overrides = settings::shortcuts(cx).clone();
    settings::assign_shortcut(
        &mut overrides,
        shortcut,
        keys.map(|keys| mira_ui::keyboard::pressed(&keys).unparse(os)),
        |keys| crate::windows::shortcuts::reserved(keys, cx),
    )?;
    settings::set_shortcuts(overrides, cx);
    Ok(())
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
    apply: fn(FontSize<MIN, MAX, DEFAULT>, &mut App),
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
            apply(size, cx);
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
    apply: fn(Option<String>, &mut App),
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
            apply(font, cx);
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
                    settings::set_color(variant, token, None, cx)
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
                        settings::set_color(variant, token, Some(color), cx)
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

pub(crate) fn apply_changes(impact: settings::ChangeImpact, cx: &mut App) {
    if impact.shortcuts {
        crate::windows::shortcuts::apply(cx);
    }
    if impact.redact {
        super::redacted::init(cx);
        if let Some(resources) = TabRegistry::resources(cx) {
            resources.extras.set_redact(settings::redact(cx));
        }
        super::client::retitle(cx);
    }
    if impact.settings_window {
        notify(cx);
    }
}

fn notify(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(window) = single_window::shown::<SettingsWindow>(cx) {
            let _ = window.update(cx, |_, _, cx| cx.notify());
        }
    });
}

fn account_save_state(cx: &App) -> SaveState {
    match account_settings::taken_username(cx) {
        Some(_) => SaveState::Saved,
        None => account_settings::save_state(cx),
    }
}

fn save_problem(app: SaveState, accounts: SaveState) -> Option<(&'static str, std::io::ErrorKind)> {
    Some(match (app.problem(), accounts.problem()) {
        (None, None) => return None,
        (Some(error), None) => ("Couldn't save settings", error),
        (None, Some(error)) => ("Couldn't save account settings", error),
        (Some(error), Some(_)) => ("Couldn't save app and account settings", error),
    })
}

fn retry_saves(cx: &mut App) {
    settings::retry(cx);
    account_settings::retry(cx);
    cx.refresh_windows();
}

pub(super) fn save_toast(cx: &App) -> Option<Toast> {
    let (title, _) = save_problem(settings::save_state(cx), account_save_state(cx))?;
    Some(
        Toast::new(title)
            .tone(Tone::Danger)
            .body("Your changes weren't saved.")
            .action("Try again", |_, cx| {
                retry_saves(cx);
                cx.set_global(SaveProblemsChanged);
            }),
    )
}

pub(super) fn save_warning(cx: &App) -> Option<gpui::Div> {
    warning(settings::save_state(cx), account_save_state(cx), cx)
}

fn warning(app: SaveState, accounts: SaveState, cx: &App) -> Option<gpui::Div> {
    use std::io::ErrorKind;

    let (title, error) = save_problem(app, accounts)?;
    let detail = match error {
        ErrorKind::StorageFull => Some("Free up disk space and try again."),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            Some("Check that you can write to the Mira folder in Application Support.")
        }
        _ => None,
    };
    let retry = Button::new("retry-settings", "Try again")
        .size(Size::Small)
        .busy(matches!(app, SaveState::Retrying(_)) || matches!(accounts, SaveState::Retrying(_)))
        .on_click(|_, _, cx| retry_saves(cx));
    Some(
        div().flex_none().p(cx.theme().space(2.0)).child(
            Alert::new("unsaved-settings", Tone::Danger, title)
                .when_some(detail, |alert, detail| alert.body(detail))
                .action(
                    div()
                        .debug_selector(|| "retry-settings".into())
                        .child(retry),
                ),
        ),
    )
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
        |window, cx| {
            settings::follow_system(window);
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
    Labs,
}

impl Pane {
    const ALL: [Pane; 5] = [
        Pane::General,
        Pane::Appearance,
        Pane::Shortcuts,
        Pane::Remote,
        Pane::Labs,
    ];

    fn label(self) -> &'static str {
        match self {
            Pane::General => "General",
            Pane::Appearance => "Appearance",
            Pane::Shortcuts => "Shortcuts",
            Pane::Remote => "Remote access",
            Pane::Labs => "Labs",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Pane::General => Icon::Settings,
            Pane::Appearance => Icon::Palette,
            Pane::Shortcuts => Icon::Keyboard,
            Pane::Remote => Icon::MonitorSmartphone,
            Pane::Labs => Icon::FlaskConical,
        }
    }

    fn resets(self) -> bool {
        matches!(self, Pane::Appearance | Pane::Shortcuts)
    }

    fn changed(self, settings: &Settings) -> bool {
        match self {
            Self::Appearance => settings.appearance_changed(),
            Self::Shortcuts => !settings.shortcuts.is_empty(),
            Self::General | Self::Remote | Self::Labs => false,
        }
    }

    fn reset_description(self) -> &'static str {
        match self {
            Pane::General | Pane::Remote | Pane::Labs => "",
            Pane::Appearance => {
                "Mode, colors, fonts, font sizes, font smoothing and pointer cursors go back to their defaults."
            }
            Pane::Shortcuts => "Every shortcut goes back to its default.",
        }
    }
}

const PAIR_BROWSER: &str = "Pair a browser";
const PAIR_ANOTHER_DEVICE: &str = "Pair another device";
const SCAN_OR_OPEN: &str = "Scan the code or open the link on a device in your tailnet.";
const COPIED_FOR: Duration = Duration::from_secs(2);

fn remote_access_section(on: bool, pair: AnyElement, cx: &App) -> Section {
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
        remote::Reach::Connected(_) if super::redacted::on(cx) => {
            "Open your Tailscale address on your other devices.".into()
        }
        remote::Reach::Connected(origin) => format!("Open {origin} on your other devices.").into(),
        remote::Reach::Failed(_) if super::redacted::on(cx) => {
            "Tailscale couldn't be reached. Turn off Redact to see details.".into()
        }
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
            Switch::new("tailscale", "Tailscale", settings::tailscale(cx))
                .hide_label()
                .on_toggle(|on, _, cx| set_tailscale(on, cx)),
            theme,
        )
        .into_any_element(),
    });
    section.row(Row::new(PAIR_BROWSER, None, pair))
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
    let today = Local::now().date_naive();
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
                    used(today, device.last_used)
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

fn used(today: NaiveDate, at: u64) -> String {
    let Some(last) = i64::try_from(at)
        .ok()
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
    else {
        return "Last use unknown".to_owned();
    };
    match (today - last.with_timezone(&Local).date_naive()).num_days() {
        ..=0 => "Used today".to_owned(),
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
    panes: Rc<[Pane]>,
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
    copied: Option<Task<()>>,
    closed: bool,
}

impl SettingsWindow {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<remote::RemoteService>(|_, cx| cx.notify())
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
        let settings = settings::get(cx);
        let (text_size, size_changes) = size_input(
            "Interface font size",
            settings.text_size,
            settings::set_text_size,
            cx,
        );
        let settings = settings::get(cx);
        let (mono_size, mono_changes) = size_input(
            "Code font size",
            settings.mono_size,
            settings::set_mono_size,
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
            panes: Pane::ALL
                .into_iter()
                .filter(|pane| *pane != Pane::Labs || !settings::available_labs(cx).is_empty())
                .collect(),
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
                let pair = self.pair_control(cx);
                let on = settings::get(cx).remote_access;
                [remote_access_section(on, pair, cx)]
                    .into_iter()
                    .chain(paired_devices_section(cx))
                    .collect()
            }
            Pane::Labs => labs::sections(cx),
        }
    }

    fn general(&self, cx: &App) -> Vec<Section> {
        let settings = settings::get(cx);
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
        let channel = crate::updates::channel(cx);
        vec![
            Section::default()
                .row(Row::new(
                    "Open at launch",
                    None,
                    RadioGroup::new("start", "Open at launch", starts, start)
                        .on_select(|index, _, cx| settings::set_start(Start::ALL[index], cx)),
                ))
                .row(Row::new(
                    "Restart scripts at launch",
                    Some(
                        "Sign back in to saved accounts that had a script or queue running when \
                         you quit. The current script starts over, then the queue continues.",
                    ),
                    Switch::new(
                        "restart-scripts-at-launch",
                        "Restart scripts at launch",
                        settings.restart_scripts_at_launch,
                    )
                    .hide_label()
                    .on_toggle(|on, _, cx| settings::set_restart_scripts_at_launch(on, cx)),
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
                        settings::set_quit_shortcut(QuitShortcut::ALL[index], cx)
                    }),
                ))
                .row(Row::new(
                    "Close confirmation",
                    Some("Ask if closing a tab or window would stop a script."),
                    Switch::new(
                        "confirm-close",
                        "Close confirmation",
                        settings::confirm_close(cx),
                    )
                    .hide_label()
                    .on_toggle(|on, _, cx| settings::set_confirm_close(on, cx)),
                ))
                .row(Row::new(
                    "Shop load warning",
                    Some("Ask before loading a shop by ID."),
                    Switch::new(
                        "shop-warning",
                        "Shop load warning",
                        settings::shop_warning(cx),
                    )
                    .hide_label()
                    .on_toggle(|on, _, cx| settings::set_shop_warning(on, cx)),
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
                    settings::set_separate_aqw_settings(on, cx);
                }),
            )),
            Section::titled("Privacy").row(Row::new(
                "Redact",
                Some("Hide names, gear, chat, gold and rooms on screen."),
                Switch::new("redact", "Redact", settings.redact)
                    .hide_label()
                    .on_toggle(|on, _, cx| {
                        settings::set_redact(on, cx);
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
                        if settings::set_check_updates(on, cx) && on {
                            crate::updates::UpdateController::check(false, cx).detach();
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
                        crate::updates::UpdateController::state(cx),
                        Some(crate::updates::UpdateState::Restarting(_))
                    ))
                    .on_select(|index, _, cx| {
                        let picked = Channel::ALL[index];
                        if crate::updates::channel(cx) != picked {
                            settings::set_update_channel(picked, cx);
                            crate::updates::UpdateController::channel_changed(cx);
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
        let settings = settings::get(cx);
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
                    .on_select(|index, _, cx| settings::set_appearance(Appearance::ALL[index], cx)),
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
                                settings::set_font(None, cx)
                            })
                        }),
                        font_select(
                            "font",
                            "Interface font",
                            &[("System", None)],
                            &self.fonts,
                            settings.font.as_deref(),
                            settings::set_font,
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
                                    settings::set_mono_font(None, cx)
                                })
                            }),
                            font_select(
                                "mono-font",
                                "Code font",
                                &[("System", None)],
                                &self.fonts,
                                settings.mono_font.as_deref(),
                                settings::set_mono_font,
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
                            .on_toggle(|on, _, cx| settings::set_font_smoothing(!on, cx)),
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
                        .on_toggle(|on, _, cx| settings::set_pointer_cursors(on, cx)),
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
        let overrides = settings::shortcuts(cx);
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
                let mut description = None;
                let reset = (!shortcut.is_default(overrides)).then(|| {
                    let button = reset_button(shortcut, shortcut.label(), move |window, cx| {
                        record(shortcut.default_keystroke(), window, cx).ok();
                    });
                    if let Some(keys) = shortcut.default_keys()
                        && let Some(other) = shortcut.conflict(keys, overrides)
                        && let Some(default) = shortcut.default_keystroke()
                    {
                        let message = SharedString::from(format!(
                            "Can't reset while {} is used by {}.",
                            format_keystroke(&default),
                            other.label()
                        ));
                        description = Some(message.clone());
                        button.disabled(true).hide_tooltip().description(message)
                    } else {
                        button
                    }
                });
                let field = ShortcutField::new(
                    SharedString::from(format!("{shortcut:?}")),
                    shortcut.label(),
                    keys,
                )
                .on_change(record);
                section.row(Row {
                    label: shortcut.label().into(),
                    description,
                    control: h_flex()
                        .gap(layout.space(1.0))
                        .children(reset.map(|button| {
                            div()
                                .debug_selector(move || format!("{shortcut:?}-reset"))
                                .child(button)
                        }))
                        .child(field)
                        .into_any_element(),
                })
            })
    }

    fn results(&self, query: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut found = Vec::new();
        for &pane in self.panes.iter() {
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
        match pane {
            Pane::Appearance => settings::reset_appearance(cx),
            Pane::Shortcuts => settings::set_shortcuts(Default::default(), cx),
            Pane::General | Pane::Remote | Pane::Labs => {}
        }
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
            Button::new(
                "reset-accept",
                format!("Reset {}", pane.label().to_lowercase()),
            )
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

    fn pair(&mut self, invite: Option<remote::Invite>, cx: &mut Context<Self>) {
        let Some(invite) = invite else {
            return;
        };
        self.pairing = Some(Pairing {
            code: invite
                .tailscale()
                .then(|| QrCode::new("Pairing link", &invite.link))
                .flatten(),
            invite,
            copied: None,
            closed: false,
        });
        cx.notify();
    }

    fn copy_pairing_link(&mut self, cx: &mut Context<Self>) {
        let Some(pairing) = &mut self.pairing else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(pairing.invite.link.to_string()));
        pairing.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(pairing) = &mut this.pairing {
                    pairing.copied = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn open_pairing_link(&mut self, cx: &mut Context<Self>) {
        if let Some(pairing) = &self.pairing {
            cx.open_url(&pairing.invite.link);
        }
        self.close_pairing(cx);
    }

    fn close_pairing(&mut self, cx: &mut Context<Self>) {
        if let Some(pairing) = &mut self.pairing {
            pairing.closed = true;
            cx.notify();
        }
    }

    fn pair_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if !matches!(remote::reach(cx), Some(remote::Reach::Connected(_))) {
            return Button::new("pair-device", "Pair…")
                .size(Size::Small)
                .on_click(cx.listener(|this, _, _, cx| this.pair(remote::invite(cx), cx)))
                .into_any_element();
        }
        let this = cx.weak_entity();
        let menu = DropdownMenu::new("pair-menu")
            .align(Align::End)
            .trigger(
                Button::new("pair-device", "Pair")
                    .size(Size::Small)
                    .end_slot(Icon::ChevronDown),
            )
            .items(move |_, _| {
                let (here, elsewhere) = (this.clone(), this.clone());
                vec![
                    PopupItem::action("On this Mac…", move |_, cx| {
                        let _ = here.update(cx, |this, cx| this.pair(remote::invite(cx), cx));
                    }),
                    PopupItem::action("On another device…", move |_, cx| {
                        let _ = elsewhere.update(cx, |this, cx| {
                            this.pair(remote::invite_over_tailscale(cx), cx);
                        });
                    }),
                ]
            });
        div()
            .debug_selector(|| "settings-pair".into())
            .child(menu)
            .into_any_element()
    }

    fn pair_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let Some(pairing) = &self.pairing else {
            return Dialog::new("pair", false, PAIR_BROWSER);
        };
        let open = !pairing.closed && remote::waiting(&pairing.invite, cx);
        let elsewhere = pairing.invite.tailscale();
        let redact = super::redacted::on(cx);
        let closing = cx.weak_entity();
        let theme = cx.theme();
        let link = if redact {
            super::redacted::hidden(cx)
        } else {
            let link = &pairing.invite.link;
            let (address, path) = link.split_at(link.rfind('/').unwrap_or_default());
            v_flex()
                .font_family(theme.mono_family.clone())
                .text_size(theme.typography.mono)
                .child(address.to_owned())
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(path.to_owned()),
                )
        };
        let (glyph, label) = if pairing.copied.is_some() {
            (Icon::Check, "Copied")
        } else {
            (Icon::Copy, "Copy link")
        };
        let link = h_flex()
            .gap(theme.space(2.0))
            .p(theme.space(2.0))
            .child(link.flex_1().min_w_0())
            .child(
                Button::icon("copy-pairing-link", glyph, label)
                    .size(Size::Small)
                    .on_click(cx.listener(|this, _, _, cx| this.copy_pairing_link(cx))),
            );
        let code = pairing.code.clone().filter(|_| !redact);
        let title = if elsewhere {
            PAIR_ANOTHER_DEVICE
        } else {
            PAIR_BROWSER
        };
        let scannable = code.is_some();
        let field = v_flex()
            .rounded(theme.radius.control)
            .bg(theme.input_fill())
            .border_1()
            .border_color(theme.input)
            .children(code.map(|code| {
                h_flex()
                    .gap(theme.space(4.0))
                    .p(theme.space(2.0))
                    .border_b_1()
                    .border_color(theme.input)
                    .child(code)
                    .child(
                        div()
                            .id("pairing-help")
                            .role(Role::Label)
                            .aria_label(SCAN_OR_OPEN)
                            .flex_1()
                            .min_w_0()
                            .child(SCAN_OR_OPEN),
                    )
            }))
            .child(link);
        Dialog::new("pair", open, title)
            .width(theme.space(110.0))
            .when(elsewhere && !scannable, |dialog| {
                dialog.description("Open the link on a device in your tailnet.")
            })
            .body(field)
            .when(!elsewhere, |dialog| {
                dialog.default_action(
                    Button::new("open-pairing-link", "Open")
                        .variant(ButtonVariant::Primary)
                        .end_slot(Icon::ArrowUpRight)
                        .on_click(cx.listener(|this, _, _, cx| this.open_pairing_link(cx))),
                )
            })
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
        let panes = self.panes.clone();
        let tabs = Tabs::new(
            "settings-pane",
            "Settings sections",
            panes.len(),
            move |index| {
                let pane = panes[index];
                Tab::new(pane.label()).start_slot(pane.icon())
            },
        )
        .page_sidebar()
        .selected(if query.is_empty() {
            self.panes
                .iter()
                .position(|&pane| pane == self.pane)
                .unwrap_or(0)
        } else {
            usize::MAX
        })
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| this.show(this.panes[index], cx));
        });
        let changed = self.pane.changed(settings::get(cx));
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
            .size_full()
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
                    div().occlude().mr(-layout.space(2.0)).child(
                        Button::new("reset-page", "Reset to defaults…")
                            .variant(ButtonVariant::Ghost)
                            .size(Size::Small)
                            .disabled(!changed)
                            .on_click(confirm_reset),
                    ),
                )
            });
        h_flex()
            .items_stretch()
            .size_full()
            .window_text(theme)
            .bg(theme.frame)
            .key_context(FOCUS_SCOPE)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSession, window, _| window.remove_window())
            .on_action(Find::in_search(&self.search))
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(reset_dialog)
            .child(pair_dialog)
            .child(
                theme
                    .sidebar_pane()
                    .border_r_0()
                    .child(
                        window_bar(window, cx)
                            .border_b_0()
                            .child(bar_title("Settings", cx))
                            .child(drag_area().flex_1()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .p(layout.space(2.0))
                            .child(self.search.clone()),
                    )
                    .child(tabs)
                    .child(div().flex_1())
                    .child(crate::windows::updates::footer(cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .bg(theme.background)
                    .rounded_l(theme.radius.control)
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .h(layout.chrome + layout.space(3.0))
                            .pt(layout.space(3.0))
                            .child(drag_area().absolute().inset_0())
                            .child(header),
                    )
                    .children(warning(settings::save_state(cx), SaveState::Saved, cx).map(
                        |warning| {
                            warning
                                .w_full()
                                .max_w(px(600.0))
                                .mx_auto()
                                .px(layout.space(7.0))
                                .pb_0()
                        },
                    ))
                    .child(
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
                                            linear_color_stop(theme.background.opacity(0.0), 1.0),
                                        )),
                                )
                            })
                            .child(Scrollbar::new("settings-scrollbar", scroll.clone())),
                    ),
            )
    }
}

#[cfg(test)]
mod tests;
