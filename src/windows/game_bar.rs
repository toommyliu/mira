use std::{cell::RefCell, rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, MouseDownEvent,
    ParentElement as _, Pixels, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, actions, div, point,
    prelude::FluentBuilder as _, px,
};

use mira_ui::{
    ActiveTheme as _, FocusNext, FocusPrevious, PointerCursor as _, StyledExt as _, Theme, Tone,
    components::Disclosure,
    h_flex,
    nav::{self, Axis, Step, Typeahead},
    primitives::{
        Button, Dot, DropdownMenu, Field, Icon, Input, InputEvent, Kbd, MenuItem, Menubar, Numeric,
        PopoverClose, Scrollbar, Spinner, Switch,
        button::{Joined, Size, Variant},
        divider, icon,
    },
    theme::DISABLED_OPACITY,
    v_flex,
};

use super::{OpenTool, PlayerView, Tool, redacted, shortcuts};
use crate::{
    accounts::combat_profiles,
    automation::{
        auto_attack,
        auto_relogin::{self, Countdown, Recovery},
        game_settings::{FrameRate, RenderingMode, Settings as GameSettings},
        settings::Automation,
        sign_in::ConnectionStatus,
    },
    domain::{
        player::Identity,
        profiles, same_name,
        world::{Arrival, Location, PADS},
    },
    ruffle::Command,
    tabs::{script::ScriptHost, script_catalog},
};

actions!(
    mira,
    [
        ToggleScript,
        EditScriptInputs,
        ToggleAutoAttack,
        OpenBank,
        OpenJump,
        ToggleOptionsMenu,
        ToggleMinimalRendering,
        ToggleInterfaceRendering
    ]
);

const LAST_SERVER: &str = "Last server";
const MAX_TEXT: usize = 32;
const VISIBLE_CELLS: f32 = 10.5;
const SPOT_MARK: Pixels = px(12.0);
const SCROLLBAR_CLEARANCE: Pixels = px(2.0);
const OPTIONS_WIDTH: f32 = 440.0;
const COLUMN_GAP: f32 = 6.0;
const AUTOMATION_WIDTH: f32 = 248.0;
const RELOGIN_NUMBER_WIDTH: f32 = 48.0;
const RELOGIN_UNIT: &str = "s";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Delay,
    Retries,
    Backoff,
    BackoffCap,
    WalkSpeed,
    FrameRate,
    CustomName,
    CustomGuild,
}

impl Setting {
    const ALL: [Setting; 8] = [
        Setting::Delay,
        Setting::Retries,
        Setting::Backoff,
        Setting::BackoffCap,
        Setting::WalkSpeed,
        Setting::FrameRate,
        Setting::CustomName,
        Setting::CustomGuild,
    ];

    fn label(self) -> &'static str {
        match self {
            Setting::Delay => "Delay",
            Setting::Retries => "Retries",
            Setting::Backoff => "Backoff",
            Setting::BackoffCap => "Backoff cap",
            Setting::WalkSpeed => "Walk speed",
            Setting::FrameRate => "Frame rate",
            Setting::CustomName => "Name",
            Setting::CustomGuild => "Guild",
        }
    }

    fn range(self, relogin: &auto_relogin::Settings) -> Option<(u32, u32)> {
        match self {
            Setting::Delay => Some(auto_relogin::Settings::DELAY_SECONDS),
            Setting::Retries => Some(auto_relogin::Settings::RETRIES),
            Setting::Backoff => Some(auto_relogin::Settings::BACKOFF_SECONDS),
            Setting::BackoffCap => Some(relogin.backoff_caps()),
            Setting::WalkSpeed => Some(GameSettings::WALK_SPEEDS),
            Setting::FrameRate => Some(FrameRate::RANGE),
            Setting::CustomName | Setting::CustomGuild => None,
        }
    }

    fn numeric(self, relogin: &auto_relogin::Settings) -> Option<Numeric> {
        self.range(relogin).map(|(min, max)| Numeric {
            min: min.into(),
            max: max.into(),
            step: 1,
        })
    }

    fn pill(self) -> bool {
        matches!(self, Setting::WalkSpeed | Setting::FrameRate)
    }

    fn input(self, cx: &mut App) -> Entity<Input> {
        cx.new(|cx| {
            let input = Input::new(self.label(), cx).small();
            let input = match self.numeric(&auto_relogin::Settings::default()) {
                Some(numeric) => input.numeric(numeric),
                None => input.max_length(MAX_TEXT),
            };
            if self.pill() { input.pill() } else { input }
        })
    }

    fn value(self, automation: &Automation) -> String {
        let relogin = || automation.auto_relogin();
        let game = || automation.game_settings();
        match self {
            Setting::Delay => relogin().delay_seconds.to_string(),
            Setting::Retries => relogin().retries.to_string(),
            Setting::Backoff => relogin().backoff_seconds.to_string(),
            Setting::BackoffCap => relogin().backoff_cap_seconds.to_string(),
            Setting::WalkSpeed => game().walk_speed.to_string(),
            Setting::FrameRate => automation
                .frame_rate()
                .map(|fps| fps.to_string())
                .unwrap_or_default(),
            Setting::CustomName => game().custom_name.unwrap_or_default(),
            Setting::CustomGuild => game().custom_guild.unwrap_or_default(),
        }
    }

    fn commit(self, text: String, view: &mut PlayerView, cx: &mut Context<PlayerView>) {
        match (self, text.parse::<u32>()) {
            (Setting::CustomName, _) => {
                view.change_game_settings(move |settings| settings.custom_name = Some(text), cx)
            }
            (Setting::CustomGuild, _) => {
                view.change_game_settings(move |settings| settings.custom_guild = Some(text), cx)
            }
            (Setting::Delay, Ok(value)) => {
                view.change_auto_relogin(move |settings| settings.delay_seconds = value, cx)
            }
            (Setting::Retries, Ok(value)) => {
                view.change_auto_relogin(move |settings| settings.retries = value, cx)
            }
            (Setting::Backoff, Ok(value)) => {
                view.change_auto_relogin(move |settings| settings.backoff_seconds = value, cx)
            }
            (Setting::BackoffCap, Ok(value)) => {
                view.change_auto_relogin(move |settings| settings.backoff_cap_seconds = value, cx)
            }
            (Setting::WalkSpeed, Ok(value)) => {
                view.change_game_settings(move |settings| settings.walk_speed = value, cx)
            }
            (Setting::FrameRate, Ok(value)) => view.change_frame_rate(value, cx),
            (_, Err(_)) => {}
        }
    }

    fn is_default(self, automation: &Automation) -> bool {
        let game = automation.game_settings();
        match self {
            Setting::WalkSpeed => game.walk_speed == GameSettings::default().walk_speed,
            Setting::FrameRate => automation
                .frame_rate()
                .is_none_or(|fps| fps == FrameRate::DEFAULT),
            Setting::CustomName => game.custom_name.is_none(),
            Setting::CustomGuild => game.custom_guild.is_none(),
            _ => true,
        }
    }

    fn reset(self, view: &mut PlayerView, cx: &mut Context<PlayerView>) {
        match self {
            Setting::WalkSpeed => view.change_game_settings(
                |settings| settings.walk_speed = GameSettings::default().walk_speed,
                cx,
            ),
            Setting::FrameRate => view.change_frame_rate(FrameRate::DEFAULT, cx),
            Setting::CustomName => {
                view.change_game_settings(|settings| settings.custom_name = None, cx)
            }
            Setting::CustomGuild => {
                view.change_game_settings(|settings| settings.custom_guild = None, cx)
            }
            _ => {}
        }
    }

    fn needs_game(self) -> bool {
        matches!(
            self,
            Setting::WalkSpeed | Setting::FrameRate | Setting::CustomName | Setting::CustomGuild
        )
    }

    fn enabled(self, automation: &Automation, live: bool) -> bool {
        (self != Setting::FrameRate || !automation.minimal_rendering())
            && (live || !self.needs_game())
    }
}

struct SettingInput {
    input: Entity<Input>,
    shown: RefCell<SharedString>,
}

#[derive(Clone)]
pub(super) struct GameBarInputs(Rc<[SettingInput; Setting::ALL.len()]>);

impl GameBarInputs {
    fn new(cx: &mut App) -> Self {
        Self(Rc::new(Setting::ALL.map(|setting| SettingInput {
            input: setting.input(cx),
            shown: RefCell::default(),
        })))
    }

    fn get(&self, setting: Setting) -> &Entity<Input> {
        &self.0[setting as usize].input
    }

    fn edited(&self, setting: Setting, text: &str) -> bool {
        text != self.0[setting as usize].shown.borrow().as_str()
    }

    fn show(&self, setting: Setting, value: &str, cx: &mut App) {
        let field = &self.0[setting as usize];
        let shown = SharedString::from(value);
        if field.input.read(cx).text() != value {
            field
                .input
                .update(cx, |input, cx| input.set_text(&shown, cx));
        }
        field.shown.replace(shown);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GameOption {
    InfiniteRange,
    ProvokeCell,
    EnemyMagnet,
    HidePlayers,
    SkipCutscenes,
    Animations,
    Collisions,
    Ads,
    AntiCounter,
    AntiAfk,
    AutoZone,
}

impl GameOption {
    fn available_in_lite(self) -> bool {
        matches!(
            self,
            Self::ProvokeCell | Self::AntiCounter | Self::AntiAfk | Self::AutoZone
        )
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            GameOption::InfiniteRange => "Infinite range",
            GameOption::ProvokeCell => "Provoke cell",
            GameOption::EnemyMagnet => "Enemy magnet",
            GameOption::HidePlayers => "Hide players",
            GameOption::SkipCutscenes => "Skip cutscenes",
            GameOption::Animations => "Animations",
            GameOption::Collisions => "Collisions",
            GameOption::Ads => "Ads",
            GameOption::AntiCounter => "Anti-counter",
            GameOption::AntiAfk => "Anti-AFK",
            GameOption::AutoZone => "Auto zone",
        }
    }

    fn held_on(self, settings: &GameSettings) -> bool {
        self == GameOption::SkipCutscenes && settings.rendering.minimal()
    }

    fn field(self, settings: &mut GameSettings) -> &mut bool {
        match self {
            GameOption::InfiniteRange => &mut settings.infinite_range,
            GameOption::ProvokeCell => &mut settings.provoke_cell,
            GameOption::EnemyMagnet => &mut settings.enemy_magnet,
            GameOption::HidePlayers => &mut settings.hide_players,
            GameOption::SkipCutscenes => &mut settings.skip_cutscenes,
            GameOption::Animations => &mut settings.animations,
            GameOption::Collisions => &mut settings.collisions,
            GameOption::Ads => &mut settings.ads,
            GameOption::AntiCounter => &mut settings.anti_counter,
            GameOption::AntiAfk => &mut settings.anti_afk,
            GameOption::AutoZone => &mut settings.auto_zone,
        }
    }
}

#[derive(Clone, Copy)]
enum Gameplay {
    Option(GameOption),
    Rendering,
    WalkSpeed,
    FrameRate,
}

const GAMEPLAY: [Gameplay; 14] = [
    Gameplay::Option(GameOption::InfiniteRange),
    Gameplay::Option(GameOption::ProvokeCell),
    Gameplay::Option(GameOption::EnemyMagnet),
    Gameplay::Rendering,
    Gameplay::Option(GameOption::HidePlayers),
    Gameplay::Option(GameOption::SkipCutscenes),
    Gameplay::Option(GameOption::Animations),
    Gameplay::Option(GameOption::Collisions),
    Gameplay::Option(GameOption::AntiCounter),
    Gameplay::Option(GameOption::AutoZone),
    Gameplay::Option(GameOption::Ads),
    Gameplay::Option(GameOption::AntiAfk),
    Gameplay::WalkSpeed,
    Gameplay::FrameRate,
];

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = mira, no_json)]
pub(crate) struct ToggleOption(pub(crate) GameOption);

pub(super) struct BarState {
    inputs: GameBarInputs,
    location: Option<Location>,
    map_revision: u64,
    identity: Option<Identity>,
    toggle_panel: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl BarState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<PlayerView>) -> Self {
        let inputs = GameBarInputs::new(cx);
        let subscriptions = Self::watch(&inputs, window, cx);
        Self {
            inputs,
            location: None,
            map_revision: 0,
            identity: None,
            toggle_panel: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn move_to(&mut self, window: &mut Window, cx: &mut Context<PlayerView>) {
        self._subscriptions = Self::watch(&self.inputs, window, cx);
    }

    fn watch(
        inputs: &GameBarInputs,
        window: &mut Window,
        cx: &mut Context<PlayerView>,
    ) -> Vec<Subscription> {
        let mut subscriptions = Vec::new();
        for setting in Setting::ALL {
            let input = inputs.get(setting);
            subscriptions.push(cx.subscribe(input, move |view, _, event, cx| {
                if let InputEvent::Submitted = event {
                    view.commit(setting, cx);
                }
            }));
            subscriptions.push(
                cx.on_blur(&input.focus_handle(cx), window, move |view, _, cx| {
                    view.commit(setting, cx)
                }),
            );
        }
        subscriptions
    }

    pub(super) fn located(&mut self, arrival: Option<Arrival>) -> Option<Identity> {
        let Some(arrival) = arrival else {
            self.location = None;
            return None;
        };
        if arrival.joined
            || self
                .location
                .as_ref()
                .is_none_or(|old| !old.same_map(&arrival.location))
        {
            self.map_revision += 1;
        }
        self.location = Some(arrival.location);
        arrival.identity
    }

    pub(super) fn location(&self) -> Option<&Location> {
        self.location.as_ref()
    }

    pub(super) fn identified(&mut self, identity: Option<Identity>) {
        self.identity = identity;
    }

    pub(super) fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    pub(super) fn character(&self) -> Option<&str> {
        self.identity
            .as_ref()
            .map(|identity| identity.name.as_str())
    }
}

struct Options {
    lite: bool,
    automation: Automation,
    live: bool,
    name: SharedString,
    guild: SharedString,
    inputs: GameBarInputs,
    redacted: bool,
}

struct Relogin {
    automation: Automation,
    status: Option<String>,
    servers: Vec<String>,
    inputs: GameBarInputs,
}

pub(super) fn on_actions<E: gpui::InteractiveElement>(
    element: E,
    view: Entity<PlayerView>,
    can_edit: bool,
    client: WeakEntity<super::Client>,
) -> E {
    let on = |f: fn(&mut PlayerView, &mut Context<PlayerView>)| {
        let view = view.clone();
        move |cx: &mut App| view.update(cx, f)
    };
    let (script, attack, bank, jump, options, minimal, interface) = (
        on(PlayerView::toggle_script),
        on(PlayerView::toggle_auto_attack),
        on(PlayerView::open_bank),
        on(|view, cx| view.toggle_panel("jump", cx)),
        on(|view, cx| view.toggle_panel("options", cx)),
        on(|view, cx| view.toggle_rendering(RenderingMode::Minimal, cx)),
        on(|view, cx| view.toggle_rendering(RenderingMode::InterfaceOnly, cx)),
    );
    let edit = on(PlayerView::edit_inputs);
    let element = if can_edit {
        element.on_action(move |_: &EditScriptInputs, _, cx| edit(cx))
    } else {
        element
    };
    element
        .on_action(move |_: &ToggleScript, _, cx| script(cx))
        .on_action(move |_: &ToggleAutoAttack, _, cx| attack(cx))
        .on_action(move |_: &OpenBank, _, cx| bank(cx))
        .on_action(move |_: &OpenJump, _, cx| jump(cx))
        .on_action(move |_: &ToggleOptionsMenu, _, cx| options(cx))
        .on_action(move |_: &ToggleMinimalRendering, _, cx| minimal(cx))
        .on_action(move |_: &ToggleInterfaceRendering, _, cx| interface(cx))
        .on_action(move |action: &ToggleOption, _, cx| {
            let option = action.0;
            let on = |view: &PlayerView| *option.field(&mut view.automation.game_settings());
            let before = on(view.read(cx));
            view.update(cx, |view, cx| view.toggle_option(option, cx));
            let after = on(view.read(cx));
            if after != before {
                let _ = client.update(cx, |client, cx| {
                    client.show_status(option.label(), after, cx)
                });
            }
        })
}

impl PlayerView {
    fn in_game(&self) -> bool {
        self.bar.location.is_some() && self.player_running()
    }

    pub(super) fn toggle_script(&mut self, cx: &mut Context<Self>) {
        let status = self.script.status();
        if status.can_stop {
            self.stop_script(cx);
        } else if status.can_run && !self.asking_inputs(cx) {
            self.request_start(cx);
        }
    }

    fn toggle_auto_attack(&mut self, cx: &mut Context<Self>) {
        if self.in_game() {
            self.change_auto_attack(|settings| settings.enabled = !settings.enabled, cx);
        }
    }

    fn open_bank(&mut self, _: &mut Context<Self>) {
        if !self.session.is_lite() && self.in_game() {
            self.command(Command::OpenBank);
        }
    }

    fn reload_map(&mut self, cx: &mut Context<Self>) {
        let reply = self.request(Command::ReloadMap);
        cx.spawn(async move |this, cx| {
            let message = match reply.recv().await {
                Ok(Ok(true)) | Err(_) => return,
                Ok(Ok(false)) => "The map didn’t finish loading. Try again.".to_owned(),
                Ok(Err(error)) => error.to_string(),
            };
            let _ = this.update(cx, |_, cx| {
                cx.emit(super::TabRequest::MapReloadFailed(message))
            });
        })
        .detach();
    }

    fn toggle_panel(&mut self, trigger: &'static str, cx: &mut Context<Self>) {
        self.bar.toggle_panel = Some(trigger);
        cx.notify();
    }

    fn toggle_option(&mut self, option: GameOption, cx: &mut Context<Self>) {
        let mut settings = self.automation.game_settings();
        if self.in_game()
            && (!self.session.is_lite() || option.available_in_lite())
            && !option.held_on(&settings)
        {
            let on = !*option.field(&mut settings);
            self.change_game_settings(move |settings| *option.field(settings) = on, cx);
        }
    }

    fn toggle_rendering(&mut self, mode: RenderingMode, cx: &mut Context<Self>) {
        if !self.session.is_lite() && self.in_game() {
            let mut rendering = self.automation.game_settings().rendering;
            rendering.toggle(mode);
            self.change_game_settings(move |settings| settings.rendering.set(rendering.mode()), cx);
        }
    }

    fn commit(&mut self, setting: Setting, cx: &mut Context<Self>) {
        let text = self.bar.inputs.get(setting).read(cx).text();
        if self.bar.inputs.edited(setting, text)
            && setting.enabled(&self.automation, self.in_game())
        {
            setting.commit(text.to_owned(), self, cx);
        }
        self.show_value(setting, cx);
    }

    fn reset(&mut self, setting: Setting, cx: &mut Context<Self>) {
        setting.reset(self, cx);
        self.show_value(setting, cx);
    }

    fn show_value(&self, setting: Setting, cx: &mut Context<Self>) {
        let value = setting.value(&self.automation);
        self.bar.inputs.show(setting, &value, cx);
    }

    fn bar_dismissed(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle(cx), cx);
        let covered = self
            .dialog_area
            .filter(|_| self.open_dialog(cx).is_some())
            .map_or(self.player_bounds, |area| area.games);
        if covered.contains(&event.position) {
            self.mouse.swallow(event.button);
            cx.stop_propagation();
        }
    }

    fn options(&self, cx: &App) -> Options {
        let redact = redacted::on(cx);
        let identity = self.bar.identity.as_ref().filter(|_| !redact);
        let name = match identity {
            _ if redact => Some("Player".to_owned()),
            Some(identity) => Some(identity.name.clone()),
            None => self.username().map(str::to_owned),
        };
        let guild = identity.and_then(|identity| identity.guild.clone());
        Options {
            lite: self.session.is_lite(),
            automation: self.automation.clone(),
            live: self.in_game(),
            name: name.unwrap_or_default().into(),
            guild: guild.unwrap_or_default().into(),
            inputs: self.bar.inputs.clone(),
            redacted: redact,
        }
    }

    fn relogin(&self) -> Relogin {
        Relogin {
            automation: self.automation.clone(),
            status: self.login_status().ok().flatten().and_then(status),
            servers: self.servers.clone(),
            inputs: self.bar.inputs.clone(),
        }
    }
}

fn update(
    this: &WeakEntity<PlayerView>,
    cx: &mut App,
    f: impl FnOnce(&mut PlayerView, &mut Context<PlayerView>),
) {
    let _ = this.update(cx, f);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Column {
    Cell,
    Pad,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Spot {
    column: Column,
    row: usize,
}

#[derive(PartialEq, Debug)]
enum JumpKey {
    Move(Spot),
    Travel {
        cell: String,
        pad: String,
        keep_open: bool,
    },
}

#[derive(Default)]
struct JumpMenu {
    cell: Option<String>,
    cells: Option<Rc<[String]>>,
    pads: Rc<[String]>,
    loading: Option<gpui::Task<()>>,
}

impl JumpMenu {
    fn load(&mut self, view: &Entity<PlayerView>, here: &Location, cx: &mut Context<Self>) {
        let answer = view.read(cx).request(|reply| Command::JumpChoices {
            here: here.clone(),
            include_cells: self.cells.is_none(),
            reply,
        });
        self.cell = Some(here.cell.clone());
        self.pads = Rc::default();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = answer.recv().await;
            let _ = this.update(cx, |menu, cx| {
                menu.loading = None;
                if let Ok(Some(choices)) = result {
                    if let Some(cells) = choices.cells {
                        menu.cells = Some(cells.into());
                    }
                    menu.pads = choices.pads.into();
                }
                cx.notify();
            });
        }));
    }

    fn choices(&self, here: Location) -> Result<JumpList, &'static str> {
        let Some(cells) = &self.cells else {
            return Err(if self.loading.is_some() {
                "Loading cells…"
            } else {
                "Couldn’t load cells"
            });
        };
        Ok(JumpList {
            cell: here.cell,
            pad: here.pad,
            cells: cells.clone(),
            cell_pads: self.pads.clone(),
        })
    }
}

#[derive(Clone)]
struct JumpList {
    cell: String,
    pad: String,
    cells: Rc<[String]>,
    cell_pads: Rc<[String]>,
}

fn current_spot(location: &JumpList) -> Spot {
    if location.cells.is_empty() {
        let row = PADS
            .iter()
            .position(|pad| pad.eq_ignore_ascii_case(&location.pad));
        return Spot {
            column: Column::Pad,
            row: row.unwrap_or(0),
        };
    }
    let row = location
        .cells
        .iter()
        .position(|cell| *cell == location.cell);
    Spot {
        column: Column::Cell,
        row: row.unwrap_or(0),
    }
}

fn jump_key(
    location: &JumpList,
    at: Spot,
    event: &KeyDownEvent,
    typeahead: &mut Typeahead,
) -> Option<JumpKey> {
    let now = Instant::now();
    typeahead.end_unless_typed(&event.keystroke);
    let len = |column| match column {
        Column::Cell => location.cells.len(),
        Column::Pad => PADS.len(),
    };
    let labels = |column| -> Vec<(usize, &str)> {
        match column {
            Column::Cell => location
                .cells
                .iter()
                .map(String::as_str)
                .enumerate()
                .collect(),
            Column::Pad => PADS.iter().copied().enumerate().collect(),
        }
    };
    let key = event.keystroke.key.as_str();
    let across = match key {
        "left" => Some(Column::Cell),
        "right" => Some(Column::Pad),
        "tab" => Some(match at.column {
            Column::Cell => Column::Pad,
            Column::Pad => Column::Cell,
        }),
        _ => None,
    };
    if key == "enter" || (key == "space" && !typeahead.typing(now)) {
        let (cell, pad) = match at.column {
            Column::Cell => (location.cells[at.row].clone(), location.pad.clone()),
            Column::Pad => (location.cell.clone(), PADS[at.row].to_string()),
        };
        return Some(JumpKey::Travel {
            cell,
            pad,
            keep_open: event.keystroke.modifiers.shift,
        });
    }
    if let Some(column) = across {
        return (len(column) > 0).then(|| {
            JumpKey::Move(Spot {
                column,
                row: at.row.min(len(column) - 1),
            })
        });
    }
    Step::from_key(event, Axis::Vertical)
        .and_then(|step| nav::step(Some(at.row), len(at.column), step, true, |_| true))
        .or_else(|| {
            let labels = labels(at.column).into_iter();
            typeahead.find(&event.keystroke, now, labels, Some(at.row))
        })
        .map(|row| {
            JumpKey::Move(Spot {
                column: at.column,
                row,
            })
        })
}

enum Detail {
    Stopped,
    Working(SharedString),
    Counting(SharedString, Countdown),
}

fn relogin_value(view: &PlayerView) -> Option<Detail> {
    if !view.automation.auto_relogin().enabled {
        return None;
    }
    match view.login_status().ok()?? {
        ConnectionStatus::Reconnecting(Recovery::Attempt { attempt, of }) => {
            Some(Detail::Working(format!("Attempt {attempt} of {of}").into()))
        }
        ConnectionStatus::Reconnecting(
            Recovery::Waiting(countdown) | Recovery::Backoff { countdown, .. },
        ) => Some(Detail::Counting("Waiting".into(), *countdown)),
        ConnectionStatus::Disconnected(auto_relogin::Relogin::GaveUp(_)) => Some(Detail::Stopped),
        _ => None,
    }
}

fn status(connection: &ConnectionStatus) -> Option<String> {
    match connection {
        ConnectionStatus::Reconnecting(recovery) => Some(match recovery {
            Recovery::Waiting(_) => "Connection lost, waiting to log in".into(),
            Recovery::Attempt { attempt, of } => {
                format!("Logging in, attempt {attempt} of {of}")
            }
            Recovery::Backoff { attempt, of, .. } => {
                format!("Attempt {attempt} of {of} failed, waiting to retry")
            }
        }),
        ConnectionStatus::Disconnected(auto_relogin::Relogin::GaveUp(reason)) => {
            Some(format!("Stopped: {}", super::capitalized(reason)))
        }
        _ => None,
    }
}

fn bar_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id, label)
        .variant(Variant::Ghost)
        .size(Size::Small)
}

fn trigger(
    id: &'static str,
    title: &'static str,
    value: Option<Detail>,
    on: Option<bool>,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let state = match on {
        Some(true) => ", on",
        Some(false) => ", off",
        None => "",
    };
    let label = match &value {
        Some(Detail::Stopped) => format!("{title}{state}: Stopped"),
        Some(Detail::Working(value) | Detail::Counting(value, _)) => {
            format!("{title}{state}: {value}")
        }
        None => format!("{title}{state}"),
    };
    let status = match value {
        Some(Detail::Stopped) => Some(Dot::new(Tone::Attention).into_any_element()),
        Some(Detail::Working(label)) => Some(
            Spinner::new(SharedString::from(format!("{id}-working")))
                .label(label)
                .size(px(14.0))
                .into_any_element(),
        ),
        Some(Detail::Counting(label, countdown)) => Some(
            Spinner::new(SharedString::from(format!("{id}-countdown")))
                .label(label)
                .size(px(14.0))
                .countdown(countdown.from, countdown.until)
                .into_any_element(),
        ),
        None => on.map(|on| {
            div()
                .relative()
                .text_color(theme.muted_foreground)
                .child(div().invisible().child("Off"))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .child(if on { "On" } else { "Off" }),
                )
                .into_any_element()
        }),
    };
    bar_button(id, label)
        .child(div().flex_none().child(title))
        .children(status)
}

pub(super) enum ScriptControl {
    Start(Option<SharedString>),
    Stop(SharedString),
    Stopping(SharedString),
}

impl ScriptControl {
    fn verb(&self) -> &'static str {
        match self {
            ScriptControl::Start(_) => "Run",
            ScriptControl::Stop(_) => "Stop",
            ScriptControl::Stopping(_) => "Stopping",
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            ScriptControl::Start(None) => self.verb().to_owned(),
            ScriptControl::Start(Some(name))
            | ScriptControl::Stop(name)
            | ScriptControl::Stopping(name) => format!("{} {name}", self.verb()),
        }
    }
}

pub(super) fn script_control(view: &PlayerView, cx: &App) -> ScriptControl {
    if !view.player_running() {
        return ScriptControl::Start(None);
    }
    let status = view.script.status();
    let Some(shown) = &status.shown else {
        return ScriptControl::Start(None);
    };
    let name = script_catalog::name(&shown.entry, cx);
    match (status.can_stop, status.can_run) {
        (true, _) => ScriptControl::Stop(name),
        (false, true) => ScriptControl::Start(Some(name)),
        (false, false) => ScriptControl::Stopping(name),
    }
}

struct Bar {
    lite: bool,
    switchable: bool,
    inset: Pixels,
    available: bool,
    live: bool,
    relogin: bool,
    login_captured: bool,
    relogin_detail: Option<Detail>,
    attack: bool,
    script: ScriptControl,
    activity: Option<SharedString>,
    asking_inputs: bool,
    can_load: bool,
    can_edit: bool,
    loading_options: bool,
    toggle_panel: Option<&'static str>,
}

pub(super) fn min_width(window: &Window, theme: &Theme) -> Pixels {
    let labels = "WindowsOptionsAuto reloginOffAuto attackOffStoppingJumpBank";
    let size = theme.typography.body;
    px(204.0)
        + theme.layout.control_sm
        + theme.layout.space(0.5)
        + super::text_width(labels, size, FontWeight::MEDIUM, window, theme).ceil()
}

pub(super) fn bar(view: &mut PlayerView, cx: &mut Context<PlayerView>) -> impl IntoElement {
    let script = script_control(view, cx);
    let available = view.player_running();
    let bar = Bar {
        lite: view.session.is_lite(),
        switchable: view.switch_character(cx).is_some(),
        inset: view.bar_layout.inset,
        activity: if !super::redacted::on(cx) && (view.tiled || view.bar_layout.sidebar_hidden) {
            view.script_activity()
        } else {
            None
        },
        available,
        live: view.in_game(),
        relogin: available && view.automation.auto_relogin().enabled,
        login_captured: view.captured_login.is_some(),
        relogin_detail: relogin_value(view),
        attack: available && view.automation.auto_attack().enabled,
        script,
        asking_inputs: view.asking_inputs(cx),
        can_load: view.can_load(cx),
        can_edit: view.can_edit_inputs(cx),
        loading_options: view.script.loading_options.is_some(),
        toggle_panel: view.bar.toggle_panel.take(),
    };
    menubar(bar, cx.weak_entity(), cx)
}

fn menubar(bar: Bar, this: WeakEntity<PlayerView>, cx: &App) -> Menubar {
    let (can_load, can_edit) = (bar.can_load, bar.can_edit);
    let theme = cx.theme();
    let layout = theme.layout;
    let menubar = Menubar::new(("game-bar", this.entity_id()), "Game")
        .flex_none()
        .w_full()
        .h(cx.theme().layout.chrome)
        .gap(layout.space(0.5))
        .pr(layout.space(1.5))
        .child(super::client::drag_area().flex_none().w(bar.inset))
        .menu(trigger("windows", "Windows", None, None, cx), |_, cx| {
            windows_menu(cx)
        })
        .popover(trigger("options", "Options", None, None, cx), {
            let this = this.clone();
            move |close, window, cx| match this.read_with(cx, |view, cx| view.options(cx)) {
                Ok(options) => options_panel(options, &this, close, window, cx),
                Err(_) => div().into_any_element(),
            }
        })
        .row_popover(
            trigger(
                "auto-relogin",
                "Auto relogin",
                bar.relogin_detail,
                Some(bar.relogin),
                cx,
            )
            .disabled(!bar.relogin && !bar.login_captured),
            {
                let this = this.clone();
                move |_, window, cx| match this.read_with(cx, |view, _| view.relogin()) {
                    Ok(relogin) => relogin_panel(relogin, &this, window, cx),
                    Err(_) => div().into_any_element(),
                }
            },
        )
        .row_popover(
            trigger("auto-attack", "Auto attack", None, Some(bar.attack), cx).disabled(!bar.live),
            {
                let this = this.clone();
                move |close, _, cx| match this.read_with(cx, |view, _| {
                    (view.automation.auto_attack(), view.in_game())
                }) {
                    Ok((attack, live)) => attack_panel(attack, live, &this, close, cx),
                    Err(_) => div().into_any_element(),
                }
            },
        )
        .child(super::client::bar_separator(cx))
        .button(script_button(bar.script, bar.asking_inputs, this.clone()).joined(Joined::Next))
        .menu(
            Button::icon("script-menu", Icon::ChevronDown, "Script options")
                .disabled(!bar.available)
                .variant(Variant::Ghost)
                .size(Size::Small)
                .joined(Joined::Previous)
                .hide_tooltip(),
            move |_, cx| script_menu(can_load, can_edit, cx),
        )
        .when(bar.loading_options, |bar| {
            bar.child(
                Spinner::new("loading-options")
                    .size(px(14.0))
                    .label("Loading options"),
            )
        })
        .child(
            super::client::drag_area()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .when_some(bar.activity, |space, activity| {
                    space.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_caption(theme.typography)
                            .text_color(theme.muted_foreground)
                            .child(activity),
                    )
                }),
        )
        .popover(
            trigger("jump", "Jump", None, None, cx).disabled(!bar.live),
            {
                let this = this.clone();
                move |close, window, cx| {
                    let Some(view) = this.upgrade() else {
                        return div().into_any_element();
                    };
                    let bar = &view.read(cx).bar;
                    let Some(here) = bar.location.clone() else {
                        return note("Log in to travel", cx);
                    };
                    let map = bar.map_revision;
                    let menu =
                        window.use_keyed_state(("jump-menu", map), cx, |_, _| JumpMenu::default());
                    if menu.read(cx).cell.as_ref() != Some(&here.cell) {
                        menu.update(cx, |menu, cx| menu.load(&view, &here, cx));
                    }
                    jump_panel(menu.read(cx).choices(here), map, &this, close, window, cx)
                }
            },
        )
        .when(!bar.lite, |menu| {
            menu.child(super::client::bar_separator(cx)).button(
                bar_button("bank", "Bank").disabled(!bar.live).on_click({
                    let this = this.clone();
                    move |_, _, cx| update(&this, cx, PlayerView::open_bank)
                }),
            )
        })
        .when(bar.switchable, |menu| {
            let this = this.clone();
            let icon = if bar.lite { Icon::Eye } else { Icon::EyeOff };
            menu.button(
                Button::icon("switch-mode", icon, super::mode::switch_label(bar.lite))
                    .size(Size::Small)
                    .on_click(move |_, _, cx| {
                        update(&this, cx, |_, cx| cx.emit(super::TabRequest::SwitchMode))
                    }),
            )
        })
        .on_dismiss(move |event, window, cx| {
            update(&this, cx, |view, cx| view.bar_dismissed(event, window, cx))
        });
    match bar.toggle_panel {
        Some(trigger) => menubar.toggle(trigger),
        None => menubar,
    }
}

#[cfg(test)]
pub(super) fn preview(inset: Pixels, cx: &App) -> Menubar {
    let bar = Bar {
        lite: false,
        switchable: true,
        inset,
        available: true,
        live: true,
        relogin: false,
        login_captured: true,
        relogin_detail: None,
        attack: false,
        script: ScriptControl::Start(Some("hunt.ts".into())),
        activity: None,
        asking_inputs: false,
        can_load: true,
        can_edit: true,
        loading_options: false,
        toggle_panel: None,
    };
    menubar(bar, WeakEntity::new_invalid(), cx)
}

fn script_button(
    script: ScriptControl,
    asking_inputs: bool,
    this: WeakEntity<PlayerView>,
) -> Button {
    let verb = script.verb();
    if matches!(script, ScriptControl::Start(None)) {
        return bar_button("script", verb).disabled(true);
    }
    let label = script.label();
    let button = bar_button("script", label.clone())
        .child(verb)
        .tooltip(label);
    match script {
        ScriptControl::Stopping(_) => button.disabled(true),
        ScriptControl::Start(_) if asking_inputs => button.disabled(true),
        ScriptControl::Start(_) | ScriptControl::Stop(_) => {
            button.on_click(move |_, _, cx| update(&this, cx, PlayerView::toggle_script))
        }
    }
}

fn script_menu(can_load: bool, can_edit: bool, cx: &App) -> Vec<MenuItem> {
    let load = MenuItem::action("Load script…", |window, cx| {
        window.dispatch_action(Box::new(super::LoadScript), cx)
    });
    let load = super::client::with_shortcut(load, &super::LoadScript, cx);
    let edit =
        |window: &mut Window, cx: &mut App| window.dispatch_action(Box::new(EditScriptInputs), cx);
    let inputs = MenuItem::action("Edit inputs…", edit);
    vec![load.disabled(!can_load), inputs.disabled(!can_edit)]
}

fn windows_menu(cx: &App) -> Vec<MenuItem> {
    let open = |label: &'static str, action: &dyn gpui::Action| {
        let dispatch = action.boxed_clone();
        let item = MenuItem::action(label, move |window, cx| {
            window.dispatch_action(dispatch.boxed_clone(), cx)
        });
        super::client::with_shortcut(item, action, cx)
    };
    [
        open("Manager", &super::OpenManager),
        open("Combat profiles", &super::OpenCombatProfiles),
        MenuItem::separator(),
    ]
    .into_iter()
    .chain(Tool::ALL.map(|tool| open(tool.label(), &OpenTool(tool))))
    .collect()
}

fn attack_panel(
    attack: auto_attack::Settings,
    live: bool,
    this: &WeakEntity<PlayerView>,
    close: &PopoverClose,
    cx: &App,
) -> AnyElement {
    let header = {
        let this = this.clone();
        let switch = Switch::new("auto-attack-enabled", "Auto attack", attack.enabled)
            .trailing()
            .disabled(!live)
            .on_toggle(move |on, _, cx| {
                update(&this, cx, |view, cx| {
                    view.change_auto_attack(|settings| settings.enabled = on, cx)
                })
            });
        let switch = match shortcuts::keys_for(&ToggleAutoAttack, cx) {
            Some(keys) => switch.end_slot(Kbd::new(keys)),
            None => switch,
        };
        div().px(cx.theme().space(2.0)).child(switch)
    };
    let current = attack
        .profile
        .clone()
        .unwrap_or_else(|| profiles::GENERIC.to_owned());
    let profile = {
        let this = this.clone();
        let chosen = attack.profile.clone();
        DropdownMenu::row("profile", "Profile", current, cx).items(move |_, cx| {
            let library = combat_profiles::library(cx);
            let names =
                std::iter::once(None).chain(library.names().map(|name| Some(name.to_owned())));
            names
                .map(|name| {
                    let selected = match (&name, &chosen) {
                        (None, None) => true,
                        (Some(name), Some(chosen)) => same_name(name, chosen),
                        _ => false,
                    };
                    let this = this.clone();
                    let label = name.clone().unwrap_or_else(|| profiles::GENERIC.to_owned());
                    MenuItem::radio(label, selected, move |_, cx| {
                        let name = name.clone();
                        update(&this, cx, |view, cx| {
                            view.change_auto_attack(|settings| settings.profile = name, cx)
                        })
                    })
                })
                .collect()
        })
    };
    let edit = {
        let close = close.clone();
        let editing = attack.profile;
        Button::new("edit-profiles", "Edit profiles…")
            .variant(Variant::Ghost)
            .w_full()
            .child(div().flex_1().min_w_0().truncate().child("Edit profiles…"))
            .on_click(move |_, window, cx| {
                close.close(window, cx);
                super::open_combat_profiles(editing.clone(), cx)
            })
    };
    automation_rows(cx)
        .child(header)
        .child(profile)
        .child(divider(cx.theme()))
        .child(edit)
        .into_any_element()
}

fn automation_rows(cx: &App) -> gpui::Div {
    v_flex()
        .w(px(AUTOMATION_WIDTH))
        .max_w_full()
        .gap(cx.theme().space(0.5))
}

fn heading(title: &'static str, cx: &App) -> impl IntoElement {
    let typography = cx.theme().typography;
    div()
        .text_caption(typography)
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

fn note(text: &'static str, cx: &App) -> AnyElement {
    let layout = cx.theme().layout;
    let typography = cx.theme().typography;
    div()
        .px(layout.space(2.0))
        .py(layout.space(1.5))
        .text_caption(typography)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

fn setting_input(
    setting: Setting,
    automation: &Automation,
    enabled: bool,
    inputs: &GameBarInputs,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let input = inputs.get(setting).clone();
    let value = setting.value(automation);
    let numeric = setting.numeric(&automation.auto_relogin());
    let focused = input.focus_handle(cx).is_focused(window);
    let refresh = input.update(cx, |input, cx| {
        input.set_disabled(!enabled, cx);
        if let Some(numeric) = numeric {
            input.set_numeric(numeric);
        }
        !focused && input.text() != value && !inputs.edited(setting, input.text())
    });
    if refresh {
        inputs.show(setting, &value, cx);
    }
    let inputs = inputs.clone();
    div().child(input).on_key_down(move |event, _, cx| {
        if event.keystroke.key == "escape" {
            inputs.show(setting, &value, cx);
        }
    })
}

fn row_label(label: &'static str, enabled: bool) -> impl IntoElement {
    div()
        .min_w_0()
        .truncate()
        .when(!enabled, |label| label.opacity(DISABLED_OPACITY))
        .child(label)
}

fn reset_button(
    setting: Setting,
    automation: &Automation,
    enabled: bool,
    this: &WeakEntity<PlayerView>,
) -> Button {
    let this = this.clone();
    let id = SharedString::from(format!("{}-reset", setting.label()));
    let disabled = !enabled || setting.is_default(automation);
    Button::icon(
        id,
        Icon::RotateCcw,
        format!("Reset {}", setting.label().to_lowercase()),
    )
    .size(Size::Small)
    .tooltip("Reset")
    .disabled(disabled)
    .when(disabled, Button::hide_tooltip)
    .on_click(move |_, _, cx| update(&this, cx, |view, cx| view.reset(setting, cx)))
}

fn options_panel(
    options: Options,
    this: &WeakEntity<PlayerView>,
    close: &PopoverClose,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let layout = cx.theme().layout;
    let Options {
        lite,
        automation,
        live,
        name,
        guild,
        inputs,
        redacted: redact,
    } = options;
    let mut settings = automation.game_settings();
    let mode = settings.rendering.mode();
    let mut switch = |option: GameOption, cx: &App| {
        let this = this.clone();
        let forced = option.held_on(&settings);
        let switch = Switch::new(
            SharedString::from(format!("{option:?}")),
            option.label(),
            forced || *option.field(&mut settings),
        )
        .disabled(!live || forced)
        .on_toggle(move |on, _, cx| {
            update(&this, cx, |view, cx| {
                view.change_game_settings(move |settings| *option.field(settings) = on, cx)
            })
        });
        let switch = switch.trailing();
        let switch = match shortcuts::keys_for(&ToggleOption(option), cx).filter(|_| !forced) {
            Some(keys) => switch.end_slot(Kbd::new(keys)),
            None => switch,
        };
        div().min_w_0().child(switch).into_any_element()
    };
    let rendering = {
        let this = this.clone();
        DropdownMenu::row("rendering", "Rendering", mode.label(), cx)
            .disabled(!live)
            .items(move |_, cx| {
                RenderingMode::ALL
                    .map(|choice| {
                        let this = this.clone();
                        let item = MenuItem::radio(choice.label(), choice == mode, move |_, cx| {
                            update(&this, cx, |view, cx| {
                                view.change_game_settings(
                                    move |settings| settings.rendering.set(choice),
                                    cx,
                                )
                            })
                        });
                        let action: &dyn gpui::Action = match choice {
                            RenderingMode::Full => return item,
                            RenderingMode::InterfaceOnly => &ToggleInterfaceRendering,
                            RenderingMode::Minimal => &ToggleMinimalRendering,
                        };
                        super::client::with_shortcut(item, action, cx)
                    })
                    .into()
            })
    };
    let identity = if redact {
        redacted::hidden(cx).into_any_element()
    } else {
        for (setting, placeholder) in [(Setting::CustomName, name), (Setting::CustomGuild, guild)] {
            inputs
                .get(setting)
                .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
        let field = |setting: Setting, window: &mut Window, cx: &mut App| {
            let enabled = setting.enabled(&automation, live);
            let input = setting_input(setting, &automation, enabled, &inputs, window, cx);
            Field::new(setting.label(), input)
                .disabled(!enabled)
                .end_slot(reset_button(setting, &automation, enabled, this))
        };
        let fields = [Setting::CustomName, Setting::CustomGuild]
            .map(|setting| div().min_w_0().child(field(setting, window, cx)));
        div()
            .grid()
            .grid_cols(2)
            .gap(layout.space(COLUMN_GAP))
            .children(fields)
            .into_any_element()
    };
    let chip = |setting: Setting, window: &mut Window, cx: &mut App| {
        let enabled = setting.enabled(&automation, live);
        h_flex()
            .min_w_0()
            .min_h(layout.control)
            .justify_between()
            .gap(layout.space(2.0))
            .child(row_label(setting.label(), enabled))
            .child(
                h_flex()
                    .flex_none()
                    .gap(layout.space(0.5))
                    .child(reset_button(setting, &automation, enabled, this))
                    .child(div().w(px(44.0)).child(setting_input(
                        setting,
                        &automation,
                        enabled,
                        &inputs,
                        window,
                        cx,
                    ))),
            )
    };
    let mut walk_speed = Some(chip(Setting::WalkSpeed, window, cx));
    let mut frame_rate = Some(chip(Setting::FrameRate, window, cx));
    let mut rendering = Some(rendering);
    let mut cell = |cell: Gameplay, cx: &App| match cell {
        Gameplay::Option(option) => switch(option, cx),
        Gameplay::Rendering => div()
            .min_w_0()
            .child(
                div()
                    .ml(-layout.space(2.0))
                    .mr(-layout.space(0.5))
                    .children(rendering.take()),
            )
            .into_any_element(),
        Gameplay::WalkSpeed => div()
            .col_start(1)
            .debug_selector(|| "walk-speed".into())
            .pt(layout.space(1.5))
            .children(walk_speed.take())
            .into_any_element(),
        Gameplay::FrameRate => div()
            .debug_selector(|| "frame-rate".into())
            .pt(layout.space(1.5))
            .children(frame_rate.take())
            .into_any_element(),
    };
    let cells: Vec<_> = GAMEPLAY
        .into_iter()
        .filter(|item| {
            !lite
                || match item {
                    Gameplay::Option(option) => option.available_in_lite(),
                    Gameplay::WalkSpeed => true,
                    Gameplay::Rendering | Gameplay::FrameRate => false,
                }
        })
        .map(|each| cell(each, cx))
        .collect();
    let can_reload = live || (lite && automation.online());
    let command = |id: &'static str,
                   label: &'static str,
                   run: fn(&mut PlayerView, &mut Context<PlayerView>)| {
        let this = this.clone();
        let close = close.clone();
        Button::new(id, label)
            .size(Size::Small)
            .on_click(move |_, window, cx| {
                update(&this, cx, run);
                close.close(window, cx);
            })
    };
    v_flex()
        .w(px(OPTIONS_WIDTH))
        .max_w_full()
        .debug_selector(|| "options-form".into())
        .gap(layout.space(3.0))
        .child(
            v_flex()
                .gap(layout.space(1.0))
                .child(heading("Gameplay", cx))
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap_x(layout.space(COLUMN_GAP))
                        .children(cells),
                ),
        )
        .when(!lite, |panel| {
            panel.child(
                v_flex()
                    .gap(layout.space(2.0))
                    .child(heading("Identity", cx))
                    .child(identity),
            )
        })
        .child(
            v_flex()
                .gap(layout.space(2.0))
                .child(heading("Actions", cx))
                .child(
                    h_flex()
                        .gap(layout.space(1.5))
                        .child(
                            command("reload-map", "Reload map", PlayerView::reload_map)
                                .disabled(!can_reload),
                        )
                        .child(
                            command("set-spawnpoint", "Set spawnpoint", |view, _| {
                                view.command(Command::SetSpawnPoint)
                            })
                            .disabled(!live),
                        ),
                ),
        )
        .into_any_element()
}

fn relogin_panel(
    relogin: Relogin,
    this: &WeakEntity<PlayerView>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let layout = cx.theme().layout;
    let settings = relogin.automation.auto_relogin();
    let mut servers = relogin.servers.clone();
    if let Some(saved) = &settings.server
        && !servers.contains(saved)
    {
        servers.push(saved.clone());
    }
    let theme = cx.theme().clone();
    let typography = theme.typography;
    let header = {
        let this = this.clone();
        let switch = Switch::new("auto-relogin-enabled", "Auto relogin", settings.enabled)
            .trailing()
            .when_some(relogin.status, Switch::description)
            .on_toggle(move |on, _, cx| {
                update(&this, cx, |view, cx| {
                    view.change_auto_relogin(move |settings| settings.enabled = on, cx)
                })
            });
        div().px(layout.space(2.0)).child(switch)
    };
    let server = {
        let this = this.clone();
        let current = settings.server.clone();
        let value = current.clone().unwrap_or_else(|| LAST_SERVER.to_owned());
        DropdownMenu::row("server", "Server", value, cx).items(move |_, _| {
            let choices = std::iter::once(None).chain(servers.iter().cloned().map(Some));
            choices
                .map(|server| {
                    let this = this.clone();
                    let label = server.clone().unwrap_or_else(|| LAST_SERVER.to_owned());
                    MenuItem::radio(label, server == current, move |_, cx| {
                        let server = server.clone();
                        update(&this, cx, |view, cx| {
                            view.change_auto_relogin(move |settings| settings.server = server, cx)
                        })
                    })
                })
                .collect()
        })
    };
    let row = || h_flex().h(layout.control).px(layout.space(2.0));
    let server_hint = relogin.servers.is_empty().then(|| {
        div()
            .px(layout.space(2.0))
            .pb(layout.space(1.0))
            .text_caption(typography)
            .text_color(theme.muted_foreground)
            .child("Log in to list the other servers")
    });
    let number = |setting: Setting, window: &mut Window, cx: &mut App| {
        row()
            .justify_between()
            .gap(layout.space(2.0))
            .child(row_label(setting.label(), true))
            .child(
                h_flex()
                    .flex_none()
                    .gap(layout.space(1.5))
                    .child(div().w(px(RELOGIN_NUMBER_WIDTH)).child(setting_input(
                        setting,
                        &relogin.automation,
                        true,
                        &relogin.inputs,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .when(setting == Setting::Retries, |unit| unit.invisible())
                            .child(RELOGIN_UNIT),
                    ),
            )
    };
    let defaults = auto_relogin::Settings::default();
    let advanced = window.use_keyed_state("relogin-advanced", cx, |_, _| {
        settings.backoff_seconds != defaults.backoff_seconds
            || settings.backoff_cap_seconds != defaults.backoff_cap_seconds
    });
    let open = *advanced.read(cx);
    let disclosure = Disclosure::new("relogin-advanced-toggle", "Advanced", open).on_toggle(
        move |open, _, cx| {
            advanced.update(cx, |advanced, cx| {
                *advanced = open;
                cx.notify();
            })
        },
    );
    automation_rows(cx)
        .child(header)
        .child(server)
        .children(server_hint)
        .child(number(Setting::Delay, window, cx))
        .child(number(Setting::Retries, window, cx))
        .child(row().child(disclosure))
        .when(open, |rows| {
            rows.child(number(Setting::Backoff, window, cx))
                .child(number(Setting::BackoffCap, window, cx))
        })
        .into_any_element()
}

fn tab() -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Default::default(),
            key: "tab".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn jump_panel(
    location: Result<JumpList, &'static str>,
    map: u64,
    this: &WeakEntity<PlayerView>,
    close: &PopoverClose,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let layout = cx.theme().layout;
    let focus = nav::focus_handle("jump", window, cx).tab_stop(true);
    let location = match location {
        Ok(location) => location,
        Err(message) => {
            return div()
                .id("jump")
                .track_focus(&focus)
                .w(px(300.0))
                .max_w_full()
                .child(note(message, cx))
                .into_any_element();
        }
    };
    let theme = cx.theme().clone();
    let spot = window.use_keyed_state(("jump-spot", map), cx, |_, _| current_spot(&location));
    let typeahead =
        window.use_keyed_state(("jump-typeahead", map), cx, |_, _| Typeahead::default());
    let start = *spot.read(cx);
    let cells_scroll = window
        .use_keyed_state(("jump-cells", map), cx, |_, _| {
            let scroll = ScrollHandle::new();
            // scroll_to_item is dropped on the first frame, before the list has measured its viewport.
            let above = (start.row as f32 + 0.5 - VISIBLE_CELLS / 2.0)
                .round()
                .max(0.0);
            let centered = layout.control * above;
            scroll.set_offset(point(px(0.0), -centered));
            scroll
        })
        .read(cx)
        .clone();
    let location = Rc::new(location);
    let travel = {
        let this = this.clone();
        let close = close.clone();
        Rc::new(
            move |cell: String, pad: String, keep_open: bool, window: &mut Window, cx: &mut App| {
                update(&this, cx, |view, _| {
                    view.command(Command::Jump { cell, pad })
                });
                if !keep_open {
                    close.close(window, cx);
                }
            },
        )
    };
    let respond = {
        let (location, spot, scroll, travel) = (
            location.clone(),
            spot.clone(),
            cells_scroll.clone(),
            travel.clone(),
        );
        move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| -> bool {
            let at = *spot.read(cx);
            let key =
                typeahead.update(cx, |typeahead, _| jump_key(&location, at, event, typeahead));
            match key {
                Some(JumpKey::Move(next)) => {
                    spot.update(cx, |spot, cx| {
                        *spot = next;
                        cx.notify();
                    });
                    if next.column == Column::Cell {
                        scroll.scroll_to_item(next.row);
                    }
                    true
                }
                Some(JumpKey::Travel {
                    cell,
                    pad,
                    keep_open,
                }) => {
                    travel(cell, pad, keep_open, window, cx);
                    true
                }
                None => false,
            }
        }
    };
    let respond = Rc::new(respond);
    let row = |spot_here: Spot, label: SharedString, here: bool, (cell, pad): (String, String)| {
        let id: ElementId = match spot_here.column {
            Column::Cell => ("cell", spot_here.row).into(),
            Column::Pad => ("pad", spot_here.row).into(),
        };
        let hover = spot.clone();
        let travel = travel.clone();
        h_flex()
            .id(id)
            .flex_none()
            .h(layout.control)
            .px(layout.space(1.5))
            .gap(layout.space(1.5))
            .rounded(theme.radius.control)
            .role(Role::MenuItemRadio)
            .aria_label(label.clone())
            .pointer_cursor(&theme)
            .when(*spot.read(cx) == spot_here, |row| {
                row.bg(theme.ghost_hover())
            })
            .child(div().flex_none().w(SPOT_MARK).when(here, |mark| {
                mark.child(icon(Icon::Check, theme.foreground).size(SPOT_MARK))
            }))
            .child(div().min_w_0().truncate().child(label))
            .on_mouse_move(move |_, _, cx| {
                hover.update(cx, |spot, cx| {
                    if *spot != spot_here {
                        *spot = spot_here;
                        cx.notify();
                    }
                })
            })
            .on_click(move |event, window, cx| {
                travel(
                    cell.clone(),
                    pad.clone(),
                    event.modifiers().shift,
                    window,
                    cx,
                )
            })
    };
    let cells: Vec<_> = location
        .cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let spot = Spot {
                column: Column::Cell,
                row: index,
            };
            row(
                spot,
                cell.clone().into(),
                *cell == location.cell,
                (cell.clone(), location.pad.clone()),
            )
        })
        .collect();
    let pads: Vec<_> = PADS
        .iter()
        .enumerate()
        .map(|(index, pad)| {
            let spot = Spot {
                column: Column::Pad,
                row: index,
            };
            let in_cell = location
                .cell_pads
                .iter()
                .any(|known| known.eq_ignore_ascii_case(pad));
            row(
                spot,
                (*pad).into(),
                location.pad.eq_ignore_ascii_case(pad),
                (location.cell.clone(), pad.to_string()),
            )
            .when(!in_cell, |row| row.text_color(theme.muted_foreground))
        })
        .collect();
    let column = |label| {
        v_flex().flex_1().min_w_0().child(
            div()
                .pl(layout.space(3.0) + SPOT_MARK)
                .pr(layout.space(1.5))
                .pb(layout.space(0.5))
                .child(heading(label, cx)),
        )
    };
    let (keys, next, previous) = (respond.clone(), respond.clone(), respond);
    h_flex()
        .id("jump")
        .items_start()
        .w(px(300.0))
        .max_w_full()
        .track_focus(&focus)
        .on_key_down(move |event, window, cx| {
            if (event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space"))
                || keys(event, window, cx)
            {
                cx.stop_propagation();
            }
        })
        .on_action(move |_: &FocusNext, window, cx| {
            next(&tab(), window, cx);
        })
        .on_action(move |_: &FocusPrevious, window, cx| {
            previous(&tab(), window, cx);
        })
        .child(
            column("Cell").child(
                div()
                    .relative()
                    .child(
                        v_flex()
                            .id("jump-cells")
                            .max_h(layout.control * VISIBLE_CELLS)
                            .when(location.cells.len() as f32 > VISIBLE_CELLS, |list| {
                                list.pr(Scrollbar::GUTTER + SCROLLBAR_CLEARANCE)
                            })
                            .overflow_y_scroll()
                            .track_scroll(&cells_scroll)
                            .when(cells.is_empty(), |list| list.child(note("No cells", cx)))
                            .children(cells),
                    )
                    .child(
                        Scrollbar::new("jump-cells-scrollbar", cells_scroll.clone()).persistent(),
                    ),
            ),
        )
        .child(
            div()
                .flex_none()
                .self_stretch()
                .w(px(1.0))
                .mx(layout.space(1.5))
                .bg(theme.border),
        )
        .child(column("Pad").children(pads))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::account_settings::{self, GameOptions},
        automation::game_settings::RenderingMode,
        domain::testing::located,
        tabs::{jobs::ScriptPhase, registry::TabPlayer},
    };

    #[gpui::test]
    fn loading_skua_options_keeps_load_script_on_the_keyboard(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let (tab, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            PlayerView::detached(window, cx)
        });
        cx.simulate_accessibility_activation();
        tab.update(cx, |view, cx| {
            view.load_script("Daily.cs".into(), false, cx);
            view.script.loading_options = Some(gpui::Task::ready(()));
            cx.notify();
        });
        cx.run_until_parked();
        let selected = |focus: &str, cx: &mut gpui::VisualTestContext| {
            let tree = crate::test_support::accessibility_tree(cx);
            tree[focus]
                .as_str()
                .and_then(|node| tree["nodes"][node]["aria"]["label"].as_str())
                .map(str::to_owned)
        };
        for _ in 0..16 {
            if selected("gpui_focus", cx).as_deref() == Some("Script options") {
                break;
            }
            cx.update(|window, cx| window.focus_next(cx));
            cx.run_until_parked();
        }
        assert_eq!(
            selected("gpui_focus", cx).as_deref(),
            Some("Script options")
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert_eq!(
            selected("active_descendant_focus", cx).as_deref(),
            Some("Load script…")
        );
        tab.update(cx, |view, cx| {
            view.script.loading_options = None;
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
        assert_eq!(
            selected("active_descendant_focus", cx).as_deref(),
            Some("Edit inputs…")
        );
    }

    #[gpui::test]
    fn stop_closes_the_question_a_start_is_asking(cx: &mut gpui::TestAppContext) {
        let folder = crate::test_support::scratch("bar-stop");
        let hunt = folder.join("hunt.ts");
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
        std::fs::write(&hunt, kills).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            account_settings::init(folder.join("characters"), cx);
            crate::script_inputs::init(folder.join("inputs"), cx);
        });
        let (tab, cx) = cx.add_window_view(PlayerView::detached);
        tab.update(cx, |tab, cx| tab.load_script(hunt, true, cx));
        cx.run_until_parked();
        tab.update(cx, |tab, cx| {
            assert!(tab.asking_inputs(cx));
            tab.toggle_script(cx);
            assert!(!tab.asking_inputs(cx), "Stop left the inputs question open");
            assert!(!tab.can_stop());
            let shown = tab.script.status().shown.clone();
            assert_eq!(
                shown.map(|shown| shown.phase),
                Some(ScriptPhase::Loaded),
                "the file is back to loaded"
            );
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn jump_loads_only_while_open_and_keeps_keyboard_focus_across_replies(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            domain::world::JumpChoices,
            ruffle::{Msg, Runtime},
        };

        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let (tab, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            PlayerView::detached(window, cx)
        });
        let (session, player) = Runtime::observed();
        tab.update(cx, |view, _| view.session = session);
        let arrive = |map: &str, cell: &str, joined: bool, cx: &mut gpui::VisualTestContext| {
            tab.update(cx, |view, cx| {
                view.bar.located(Some(Arrival {
                    location: Location {
                        map: map.into(),
                        room: None,
                        house: None,
                        cell: cell.into(),
                        pad: "Left".into(),
                    },
                    identity: None,
                    joined,
                }));
                cx.notify();
            });
            cx.run_until_parked();
        };
        let move_to =
            |map: &str, cell: &str, cx: &mut gpui::VisualTestContext| arrive(map, cell, false, cx);
        let next = || {
            player.try_iter().find_map(|message| match message {
                Msg::Command(command) => Some(command),
                _ => None,
            })
        };
        let request = |cell: &str, cells: bool| {
            let Some(Command::JumpChoices {
                here,
                include_cells,
                reply,
            }) = next()
            else {
                panic!("expected Jump choices for {cell}");
            };
            assert_eq!(here.cell, cell);
            assert_eq!(include_cells, cells);
            reply
        };

        move_to("battleon", "r2", cx);
        assert!(next().is_none());
        tab.update(cx, |view, cx| view.toggle_panel("jump", cx));
        cx.run_until_parked();
        let first = request("r2", true);
        move_to("battleon", "r2", cx);
        assert!(next().is_none());
        first
            .try_send(Some(JumpChoices {
                cells: Some(vec!["Enter".into(), "r2".into(), "r3".into()]),
                pads: vec!["Left".into()],
            }))
            .unwrap();
        cx.run_until_parked();
        cx.simulate_event(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        cx.run_until_parked();
        assert!(next().is_none());
        cx.simulate_keystrokes("down shift-enter");
        cx.run_until_parked();
        assert!(
            matches!(next(), Some(Command::Jump { cell, pad }) if cell == "r3" && pad == "Left")
        );

        move_to("battleon", "r3", cx);
        let old_cell = request("r3", false);
        move_to("battleon", "Enter", cx);
        let old_file = request("Enter", false);
        assert!(old_cell.is_closed());
        arrive("battleon", "Enter", true, cx);
        let replacement = request("Enter", true);
        assert!(old_file.is_closed());
        move_to("battleon", "Enter", cx);
        assert!(next().is_none());
        replacement
            .try_send(Some(JumpChoices {
                cells: Some(vec!["Enter".into(), "Vault".into()]),
                pads: vec!["Left".into()],
            }))
            .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes("down shift-enter");
        cx.run_until_parked();
        assert!(
            matches!(next(), Some(Command::Jump { cell, pad }) if cell == "Vault" && pad == "Left")
        );

        move_to("battleon", "Vault", cx);
        let old_map = request("Vault", false);
        move_to("dage", "Vault", cx);
        let current = request("Vault", true);
        assert!(old_map.is_closed());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(current.is_closed());
        move_to("dage", "Boss", cx);
        assert!(next().is_none());
    }

    #[gpui::test]
    async fn lite_can_retry_without_a_location_and_reports_reload_failures(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            bridge::BridgeError,
            ruffle::{Msg, Runtime},
            test_support::screen,
            windows::Client,
        };

        let (session, player) = Runtime::observed_lite();
        let window = cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
            let client = Client::empty_for_tests(&std::env::temp_dir(), cx);
            cx.open_window(Default::default(), move |window, cx| {
                window.activate_window();
                let tab = cx.new(|cx| {
                    let mut tab = PlayerView::detached(window, cx);
                    tab.session = session;
                    tab
                });
                client.update(cx, |client, cx| client.hold(tab, window, cx));
                client
            })
        });
        let window = window.await.unwrap();
        let client = window.root(cx).unwrap();
        let tab = client.read_with(cx, |client, _| client.views().remove(0));
        let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        cx.simulate_accessibility_activation();
        let reload = |cx: &mut gpui::VisualTestContext| {
            tab.update(cx, |view, cx| view.toggle_panel("options", cx));
            assert!(screen(cx).contains("Reload map"));
            let form = cx.debug_bounds("options-form").unwrap();
            cx.simulate_click(
                point(form.left() + px(20.0), form.bottom() - px(12.0)),
                gpui::Modifiers::none(),
            );
            cx.run_until_parked();
            player.try_iter().find_map(|message| match message {
                Msg::Command(Command::ReloadMap(reply)) => Some(reply),
                _ => None,
            })
        };
        assert!(reload(cx).is_none());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        tab.update(cx, |view, _| view.automation.set_online(true));
        reload(cx).unwrap().try_send(Ok(true)).unwrap();
        assert!(!screen(cx).contains("Couldn’t reload the map"));
        reload(cx).unwrap().try_send(Ok(false)).unwrap();
        assert!(screen(cx).contains("The map didn’t finish loading"));
        reload(cx)
            .unwrap()
            .try_send(Err(BridgeError::Native("HTTP 503".into())))
            .unwrap();
        assert!(screen(cx).contains("HTTP 503"));
    }

    fn press(location: &JumpList, at: Spot, key: &'static str) -> Option<JumpKey> {
        let event = KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap().with_simulated_ime(),
            is_held: false,
            prefer_character_input: false,
        };
        jump_key(location, at, &event, &mut Typeahead::default())
    }

    #[test]
    fn jump_moves_between_cells_and_pads_from_the_keyboard() {
        let location = JumpList {
            cell: "r2".into(),
            pad: "Left".into(),
            cells: ["Enter".into(), "r2".into(), "r3".into()].into(),
            cell_pads: ["Left".into()].into(),
        };
        let spot = |column, row| Spot { column, row };
        let moved = |column, row| Some(JumpKey::Move(Spot { column, row }));
        assert_eq!(
            press(&location, spot(Column::Cell, 2), "down"),
            moved(Column::Cell, 0)
        );
        assert_eq!(
            press(&location, spot(Column::Cell, 2), "right"),
            moved(Column::Pad, 2)
        );
        assert_eq!(
            press(&location, spot(Column::Pad, 7), "left"),
            moved(Column::Cell, 2)
        );
        assert_eq!(
            press(&location, spot(Column::Cell, 1), "tab"),
            moved(Column::Pad, 1)
        );
        assert_eq!(
            press(&location, spot(Column::Cell, 0), "r"),
            moved(Column::Cell, 1)
        );
        assert_eq!(
            press(&location, spot(Column::Cell, 2), "enter"),
            Some(JumpKey::Travel {
                cell: "r3".into(),
                pad: "Left".into(),
                keep_open: false,
            })
        );
        assert_eq!(
            press(&location, spot(Column::Cell, 2), "shift-enter"),
            Some(JumpKey::Travel {
                cell: "r3".into(),
                pad: "Left".into(),
                keep_open: true,
            })
        );
        assert_eq!(
            press(&location, spot(Column::Pad, 4), "space"),
            Some(JumpKey::Travel {
                cell: "r2".into(),
                pad: "Top".into(),
                keep_open: false,
            })
        );
        assert_eq!(
            press(&location, spot(Column::Pad, 4), "shift-space"),
            Some(JumpKey::Travel {
                cell: "r2".into(),
                pad: "Top".into(),
                keep_open: true,
            })
        );
        assert_eq!(press(&location, spot(Column::Cell, 0), "x"), None);
    }

    type Panel = Rc<dyn Fn(&PopoverClose, &mut Window, &mut App) -> AnyElement>;

    struct Scene {
        title: &'static str,
        rows: bool,
        panel: Panel,
    }

    impl gpui::Render for Scene {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let layout = theme.layout;
            let panel = self.panel.clone();
            let entry = Button::new("entry", self.title)
                .variant(Variant::Ghost)
                .size(Size::Small);
            let content = move |close: &PopoverClose, window: &mut Window, cx: &mut App| {
                panel(close, window, cx)
            };
            let bar = Menubar::new("bar", "Game")
                .h(cx.theme().layout.chrome)
                .px(layout.space(1.5))
                .border_b_1()
                .border_color(theme.border);
            let bar = if self.rows {
                bar.row_popover(entry, content)
            } else {
                bar.popover(entry, content)
            };
            div()
                .key_context(mira_ui::FOCUS_SCOPE)
                .size_full()
                .window_surface(&theme)
                .child(bar.default_open(0))
        }
    }

    fn in_game_options(automation: &Automation, inputs: &GameBarInputs) -> Options {
        Options {
            lite: false,
            automation: automation.clone(),
            live: true,
            name: "Artix".into(),
            guild: "Battleon Bunch".into(),
            inputs: inputs.clone(),
            redacted: false,
        }
    }

    fn options_scene(automation: Automation, inputs: GameBarInputs) -> Scene {
        options_scene_with(automation, inputs, true, false)
    }

    fn options_scene_with(
        automation: Automation,
        inputs: GameBarInputs,
        live: bool,
        lite: bool,
    ) -> Scene {
        Scene {
            title: "Options",
            rows: false,
            panel: Rc::new(move |close, window, cx| {
                let options = Options {
                    live,
                    lite,
                    ..in_game_options(&automation, &inputs)
                };
                options_panel(options, &WeakEntity::new_invalid(), close, window, cx)
            }),
        }
    }

    #[gpui::test]
    fn options_form_fits_inside_its_panel(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let (_, cx) = cx.add_window_view(|_, cx| options_fixture(RenderingMode::Full, cx));
        cx.simulate_resize(gpui::size(px(500.0), px(520.0)));
        cx.run_until_parked();
        let panel = cx.debug_bounds("popover-panel").unwrap();
        let form = cx.debug_bounds("options-form").unwrap();
        assert_eq!(form.size.width, px(OPTIONS_WIDTH), "two-column form width");
        let inset = form.left() - panel.left();
        assert!(inset > Pixels::ZERO);
        assert_eq!(panel.right() - form.right(), inset, "inline form padding");
        let walk_speed = cx.debug_bounds("walk-speed").unwrap();
        let frame_rate = cx.debug_bounds("frame-rate").unwrap();
        assert_eq!(walk_speed.left(), form.left(), "Walk speed starts a row");
        assert_eq!(
            frame_rate.top(),
            walk_speed.top(),
            "Frame rate sits beside it"
        );
        assert!(frame_rate.left() > walk_speed.right());
    }

    #[gpui::test]
    fn redacted_options_hides_saved_identity_without_clearing_it(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let automation = Automation::default();
        automation.update_game_settings(|settings| {
            settings.custom_name = Some("Canary Alias".into());
            settings.custom_guild = Some("Canary Guild".into());
        });
        let inputs = cx.update(GameBarInputs::new);
        let scene = Scene {
            title: "Options",
            rows: false,
            panel: Rc::new({
                let automation = automation.clone();
                let inputs = inputs.clone();
                move |close, window, cx| {
                    let options = Options {
                        redacted: true,
                        ..in_game_options(&automation, &inputs)
                    };
                    options_panel(options, &WeakEntity::new_invalid(), close, window, cx)
                }
            }),
        };
        let (_, cx) = cx.add_window_view(|_, _| scene);
        cx.simulate_resize(gpui::size(px(500.0), px(520.0)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("options-form").is_some());
        assert_eq!(
            inputs
                .get(Setting::CustomName)
                .read_with(cx, |i, _| i.text().to_owned()),
            ""
        );
        assert_eq!(
            inputs
                .get(Setting::CustomGuild)
                .read_with(cx, |i, _| i.text().to_owned()),
            ""
        );
        let saved = automation.game_settings();
        assert_eq!(saved.custom_name.as_deref(), Some("Canary Alias"));
        assert_eq!(saved.custom_guild.as_deref(), Some("Canary Guild"));
    }

    #[gpui::test]
    fn toggling_an_automation_keeps_its_trigger_width(cx: &mut gpui::TestAppContext) {
        struct Triggers;

        impl gpui::Render for Triggers {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let hug = |on: bool| {
                    div()
                        .flex_none()
                        .debug_selector(move || if on { "attack-on" } else { "attack-off" }.into())
                        .child(trigger("auto-attack", "Auto attack", None, Some(on), cx))
                };
                gpui::div()
                    .flex()
                    .items_start()
                    .child(hug(true))
                    .child(hug(false))
            }
        }

        cx.update(mira_ui::init);
        let (_, cx) = cx.add_window_view(|_, _| Triggers);
        cx.run_until_parked();
        let mut width = |selector| cx.debug_bounds(selector).unwrap().size.width;
        assert_eq!(width("attack-on"), width("attack-off"));
    }

    #[gpui::test]
    fn relogin_numbers_keep_up_down_and_escape_before_the_popover(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let inputs = cx.update(GameBarInputs::new);
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            relogin_scene(false, vec!["Twilly".into()], inputs.clone())
        });
        cx.run_until_parked();
        let keys = |keys: &[&str], cx: &mut gpui::VisualTestContext| {
            for key in keys {
                cx.simulate_keystrokes(key);
                cx.run_until_parked();
            }
        };
        let focused = |setting: Setting, cx: &mut gpui::VisualTestContext| {
            let handle = cx.update(|_, cx| inputs.get(setting).focus_handle(cx));
            cx.update(|window, _| handle.is_focused(window))
        };
        let delay = inputs.get(Setting::Delay).clone();
        keys(&["down", "down", "down", "up", "up", "down"], cx);
        assert!(focused(Setting::Delay, cx));
        assert_eq!(delay.read_with(cx, |input, _| input.text().to_owned()), "4");

        keys(&["escape"], cx);
        assert_eq!(delay.read_with(cx, |input, _| input.text().to_owned()), "3");
        assert!(!focused(Setting::Delay, cx), "Escape leaves the field");
        assert!(
            cx.debug_bounds("popover-panel").is_some(),
            "and keeps the popover"
        );
        keys(&["down"], cx);
        assert!(
            focused(Setting::Retries, cx),
            "Down continues from the field it left"
        );
        keys(&["escape", "shift-tab"], cx);
        assert!(
            focused(Setting::Delay, cx),
            "Shift-Tab continues from it too"
        );
        keys(&["escape", "escape"], cx);
        assert!(cx.debug_bounds("popover-panel").is_none());
    }

    #[gpui::test]
    fn tab_skips_the_frame_rate_while_minimal_rendering_holds_it(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let automation = Automation::default();
        let inputs = cx.update(GameBarInputs::new);
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            options_scene(automation.clone(), inputs.clone())
        });
        cx.run_until_parked();
        let focused = |setting: Setting, cx: &mut gpui::VisualTestContext| {
            let handle = cx.update(|_, cx| inputs.get(setting).focus_handle(cx));
            cx.update(|window, _| handle.is_focused(window))
        };
        let tab_from = |setting: Setting, keys: &str, cx: &mut gpui::VisualTestContext| {
            let handle = cx.update(|_, cx| inputs.get(setting).focus_handle(cx));
            cx.update(|window, cx| window.focus(&handle, cx));
            cx.run_until_parked();
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
        };

        tab_from(Setting::CustomName, "shift-tab", cx);
        assert!(focused(Setting::FrameRate, cx));

        automation.update_game_settings(|settings| settings.rendering.set(RenderingMode::Minimal));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        tab_from(Setting::CustomName, "shift-tab", cx);
        assert!(!focused(Setting::FrameRate, cx));
        assert!(!focused(Setting::CustomName, cx));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert!(focused(Setting::CustomName, cx));
    }

    #[gpui::test]
    fn the_skip_cutscenes_shortcut_does_nothing_while_minimal_rendering_holds_it(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(mira_ui::init);
        let (tab, cx) = cx.add_window_view(PlayerView::detached);
        let toggle = |rendering: RenderingMode, cx: &mut gpui::VisualTestContext| {
            tab.update(cx, |view, cx| {
                view.bar.location = Some(located("battleon"));
                view.automation
                    .update_game_settings(|settings| settings.rendering.set(rendering));
                view.toggle_option(GameOption::SkipCutscenes, cx);
                view.automation.game_settings().skip_cutscenes
            })
        };

        assert!(toggle(RenderingMode::Full, cx));
        assert!(toggle(RenderingMode::Minimal, cx));
        assert!(!toggle(RenderingMode::Full, cx));
    }

    fn dismiss_options_after_run(
        name: Option<&str>,
        rate: Option<&str>,
        cx: &mut gpui::TestAppContext,
    ) -> GameOptions {
        use crate::{accounts::AccountId, ids::RunId};

        let folder = crate::test_support::scratch("options");
        let account = AccountId::of("Artix");
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
            account_settings::init(folder.clone(), cx);
            account_settings::change(&account, cx, |settings| {
                settings.options.game.custom_name = Some("Saved".into());
                settings.options.frame_rate = Some(24);
            });
        });
        cx.run_until_parked();
        let (tab, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            PlayerView::detached(window, cx)
        });
        let automation = tab.update(cx, |view, cx| {
            view.use_account_settings(account.clone(), cx);
            view.bar.location = Some(located("battleon"));
            view.automation.clone()
        });
        for (run, setting, temporary, edit) in [
            (RunId(1), Setting::CustomName, "Temporary", name),
            (RunId(2), Setting::FrameRate, "30", rate),
        ] {
            automation.update_game_settings_for_run(
                run,
                serde_json::from_str(r#"{"customName":"Temporary","frameRate":30}"#).unwrap(),
            );
            automation.settle_frame_rate(30);
            let input = tab.update(cx, |view, cx| {
                view.toggle_panel("options", cx);
                view.bar.inputs.get(setting).clone()
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
            cx.run_until_parked();
            assert_eq!(
                input.read_with(cx, |input, _| input.text().to_owned()),
                temporary
            );
            if let Some(edit) = edit {
                cx.simulate_keystrokes("cmd-a");
                cx.simulate_input(edit);
            }
            automation.end_run(run);
            automation.settle_frame_rate(24);
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let panel = cx.debug_bounds("popover-panel").unwrap();
            cx.simulate_click(
                point(panel.right() + px(5.0), panel.center().y),
                gpui::Modifiers::none(),
            );
            cx.run_until_parked();
            assert!(cx.debug_bounds("options-form").is_none());
        }
        let saved = crate::data_file::read_json::<account_settings::AccountSettings>(
            &folder.join("artix/settings.json"),
        )
        .unwrap()
        .unwrap()
        .options;
        std::fs::remove_dir_all(folder).unwrap();
        saved
    }

    #[gpui::test]
    fn dismissing_options_after_a_run_leaves_untouched_fields_alone(cx: &mut gpui::TestAppContext) {
        let saved = dismiss_options_after_run(None, None, cx);
        assert_eq!(saved.game.custom_name.as_deref(), Some("Saved"));
        assert_eq!(saved.frame_rate, Some(24));
    }

    #[gpui::test]
    fn dismissing_options_after_a_run_saves_edits(cx: &mut gpui::TestAppContext) {
        let saved = dismiss_options_after_run(Some("Edited"), Some("45"), cx);
        assert_eq!(saved.game.custom_name.as_deref(), Some("Edited"));
        assert_eq!(saved.frame_rate, Some(45));
    }

    fn tuned() -> Automation {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| settings.backoff_seconds = 10);
        automation
    }

    fn stored(setting: Setting, value: u32) -> String {
        let automation = tuned();
        match setting {
            Setting::Delay => {
                automation.update_auto_relogin(|settings| settings.delay_seconds = value);
            }
            Setting::Retries => {
                automation.update_auto_relogin(|settings| settings.retries = value);
            }
            Setting::Backoff => {
                automation.update_auto_relogin(|settings| settings.backoff_seconds = value);
            }
            Setting::BackoffCap => {
                automation.update_auto_relogin(|settings| settings.backoff_cap_seconds = value);
            }
            Setting::WalkSpeed => {
                automation.update_game_settings(|settings| settings.walk_speed = value);
            }
            Setting::FrameRate => {
                automation.set_frame_rate(value);
            }
            Setting::CustomName | Setting::CustomGuild => unreachable!("{setting:?} is text"),
        }
        setting.value(&automation)
    }

    #[test]
    fn every_number_the_panel_allows_is_kept_and_no_other() {
        for setting in Setting::ALL {
            let Some((min, max)) = setting.range(&tuned().auto_relogin()) else {
                continue;
            };
            for value in [min, max] {
                assert_eq!(
                    stored(setting, value),
                    value.to_string(),
                    "{setting:?} keeps {value}"
                );
            }
            for value in [min.checked_sub(1), max.checked_add(1)]
                .into_iter()
                .flatten()
            {
                assert_ne!(
                    stored(setting, value),
                    value.to_string(),
                    "{setting:?} changes {value}"
                );
            }
        }
    }

    #[gpui::test]
    fn the_backoff_cap_stops_stepping_at_the_backoff(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            mira_ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let inputs = cx.update(GameBarInputs::new);
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            relogin_scene(true, vec!["Twilly".into()], inputs.clone())
        });
        cx.run_until_parked();
        let cap = inputs.get(Setting::BackoffCap).clone();
        cx.update(|window, cx| window.focus(&cap.focus_handle(cx), cx));
        cap.update(cx, |input, cx| input.set_text("11", cx));
        cx.run_until_parked();
        for _ in 0..3 {
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
        }
        assert_eq!(cap.read_with(cx, |input, _| input.text().to_owned()), "10");
    }

    #[gpui::test]
    fn escape_discards_an_edit_instead_of_committing_it(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let automation = Automation::default();
        automation.update_game_settings(|settings| settings.walk_speed = 12);
        let inputs = cx.update(GameBarInputs::new);
        let (_, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            options_scene(automation.clone(), inputs.clone())
        });
        cx.run_until_parked();
        let walk_speed = inputs.get(Setting::WalkSpeed).clone();
        cx.update(|window, cx| window.focus(&walk_speed.focus_handle(cx), cx));
        cx.run_until_parked();
        cx.simulate_input("5");
        assert_ne!(
            walk_speed.read_with(cx, |input, _| input.text().to_owned()),
            "12"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(
            walk_speed.read_with(cx, |input, _| input.text().to_owned()),
            "12"
        );
    }

    fn snapshot(name: &str, height: f32, scene: impl Fn(&mut App) -> Scene + 'static) {
        mira_ui::snapshot(name, gpui::size(px(500.0), px(height)), move |_, cx| {
            let scene = scene(cx);
            cx.new(|_| scene)
        });
    }

    fn options_fixture(rendering: RenderingMode, cx: &mut App) -> Scene {
        options_fixture_with(rendering, true, cx)
    }

    fn options_fixture_with(rendering: RenderingMode, live: bool, cx: &mut App) -> Scene {
        crate::settings::init(
            std::env::temp_dir().join("mira-options-snapshot-settings.json"),
            cx,
        );
        shortcuts::apply(cx);
        cx.bind_keys([
            gpui::KeyBinding::new(
                "ctrl-alt-shift-cmd-k",
                ToggleOption(GameOption::SkipCutscenes),
                None,
            ),
            gpui::KeyBinding::new(
                "ctrl-alt-shift-cmd-e",
                ToggleOption(GameOption::EnemyMagnet),
                None,
            ),
            gpui::KeyBinding::new("ctrl-alt-shift-cmd-u", ToggleInterfaceRendering, None),
        ]);
        let automation = Automation::default();
        automation.set_frame_rate(30);
        automation.update_game_settings(|settings| {
            settings.hide_players = true;
            settings.skip_cutscenes = rendering != RenderingMode::Minimal;
            settings.walk_speed = 12;
            settings.rendering.set(rendering);
        });
        options_scene_with(automation, GameBarInputs::new(cx), live, false)
    }

    #[test]
    fn snapshot_options() {
        snapshot("game-options-lite", 300.0, |cx| {
            crate::settings::init(
                std::env::temp_dir().join("mira-lite-options-snapshot.json"),
                cx,
            );
            shortcuts::apply(cx);
            options_scene_with(Automation::default(), GameBarInputs::new(cx), true, true)
        });
        snapshot("game-options", 520.0, |cx| {
            options_fixture(RenderingMode::Full, cx)
        });
        snapshot("game-options-minimal", 520.0, |cx| {
            options_fixture(RenderingMode::Minimal, cx)
        });
        snapshot("game-options-offline", 520.0, |cx| {
            options_fixture_with(RenderingMode::InterfaceOnly, false, cx)
        });
        mira_ui::snapshot_with(
            "game-options-rendering",
            gpui::size(px(800.0), px(520.0)),
            |_, cx| {
                let scene = options_fixture(RenderingMode::Full, cx);
                cx.new(|_| scene)
            },
            |cx, window| mira_ui::hover(cx, window, 340.0, 110.0),
        );
    }

    enum TestMenu {
        Windows,
        Skua,
    }

    impl gpui::Render for TestMenu {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let layout = theme.layout;
            div().size_full().window_surface(&theme).child(
                Menubar::new("bar", "Game")
                    .h(cx.theme().layout.chrome)
                    .px(layout.space(1.5))
                    .map(|menu| match self {
                        Self::Skua => menu
                            .menu(Button::new("script", "Script options"), |_, cx| {
                                script_menu(true, true, cx)
                            }),
                        Self::Windows => menu
                            .menu(trigger("windows", "Windows", None, None, cx), |_, cx| {
                                windows_menu(cx)
                            }),
                    })
                    .default_open(0),
            )
        }
    }

    #[test]
    fn snapshot_skua_menu() {
        mira_ui::snapshot(
            "game-skua-menu",
            gpui::size(px(320.0), px(160.0)),
            |_, cx| {
                crate::settings::init(
                    std::env::temp_dir().join("mira-skua-menu-settings.json"),
                    cx,
                );
                shortcuts::apply(cx);
                cx.new(|_| TestMenu::Skua)
            },
        );
    }

    #[test]
    fn snapshot_windows_menu() {
        let settings = std::env::temp_dir().join("mira-windows-menu-snapshot-settings.json");
        mira_ui::snapshot(
            "game-windows-menu",
            gpui::size(px(320.0), px(260.0)),
            move |_, cx| {
                crate::settings::init(settings.clone(), cx);
                shortcuts::apply(cx);
                cx.new(|_| TestMenu::Windows)
            },
        );
    }

    fn attack_fixture(name: &str, names: &[&str], live: bool, cx: &mut App) -> Scene {
        let mut library = profiles::ProfileLibrary::default();
        for name in names {
            library.put(None, (*name).into(), profiles::Profile::generic());
        }
        let path = std::env::temp_dir().join(format!("mira-{name}-snapshot-profiles.json"));
        std::fs::write(&path, library.to_json()).unwrap();
        combat_profiles::init(path, cx);
        cx.bind_keys([gpui::KeyBinding::new("alt-a", ToggleAutoAttack, None)]);
        Scene {
            title: "Auto attack",
            rows: true,
            panel: Rc::new(move |close, _, cx| {
                let attack = auto_attack::Settings {
                    enabled: live,
                    profile: Some("Ultra speaker".into()),
                };
                attack_panel(attack, live, &WeakEntity::new_invalid(), close, cx)
            }),
        }
    }

    #[test]
    fn snapshot_attack() {
        let few: &[&str] = &["Daily boss", "Farming", "Ultra speaker"];
        let many: &[&str] = &[
            "Champion drakath",
            "Daily boss",
            "Farming",
            "Grim challenge",
            "Legion farming",
            "Ultra dage",
            "Ultra drago",
            "Ultra engineer",
            "Ultra speaker",
            "Ultra warden",
            "Void solo",
        ];
        snapshot("game-attack", 240.0, move |cx| {
            attack_fixture("game-attack", few, true, cx)
        });
        snapshot("game-attack-offline", 240.0, move |cx| {
            attack_fixture("game-attack-offline", few, false, cx)
        });
        let cases: [(&str, &[&str], &[&str], f32); 3] = [
            ("game-attack-profiles", few, &[], 240.0),
            ("game-attack-profiles-many", many, &[], 480.0),
            ("game-attack-profiles-typed", many, &["u"], 480.0),
        ];
        for (name, names, keys, height) in cases {
            mira_ui::snapshot_with(
                name,
                gpui::size(px(560.0), px(height)),
                move |_, cx| {
                    let scene = attack_fixture(name, names, true, cx);
                    cx.new(|_| scene)
                },
                move |cx, window| {
                    mira_ui::mouse_down(
                        cx,
                        window,
                        gpui::MouseButton::Left,
                        150.0,
                        ATTACK_PROFILE_Y,
                    );
                    mira_ui::press_keys(cx, window, keys);
                },
            );
        }
        let rows: [(&str, Option<f32>, &[&str]); 3] = [
            ("game-attack-hover", Some(ATTACK_SWITCH_Y), &[]),
            ("game-attack-focus", None, &["down"]),
            ("game-attack-focus-profile", None, &["down", "down"]),
        ];
        for (name, hover, keys) in rows {
            mira_ui::snapshot_with(
                name,
                gpui::size(px(500.0), px(160.0)),
                move |_, cx| {
                    let scene = attack_fixture(name, few, true, cx);
                    cx.new(|_| scene)
                },
                move |cx, window| {
                    if let Some(y) = hover {
                        mira_ui::hover(cx, window, 150.0, y);
                    }
                    mira_ui::press_keys(cx, window, keys);
                },
            );
        }
    }

    const ATTACK_SWITCH_Y: f32 = 56.0;
    const ATTACK_PROFILE_Y: f32 = 84.0;

    fn relogin_fixture(tuned: bool, servers: Vec<String>, cx: &mut App) -> Scene {
        relogin_scene(tuned, servers, GameBarInputs::new(cx))
    }

    fn relogin_scene(tuned: bool, servers: Vec<String>, inputs: GameBarInputs) -> Scene {
        let connection = if tuned {
            ConnectionStatus::Disconnected(auto_relogin::Relogin::On)
        } else {
            ConnectionStatus::Reconnecting(Recovery::Attempt { attempt: 2, of: 3 })
        };
        relogin_scene_in(connection, tuned, servers, inputs)
    }

    fn relogin_scene_in(
        connection: ConnectionStatus,
        tuned: bool,
        servers: Vec<String>,
        inputs: GameBarInputs,
    ) -> Scene {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| {
            settings.enabled = true;
            if tuned {
                settings.backoff_seconds = 10;
            } else {
                settings.server = Some("Twilly".into());
            }
        });
        Scene {
            title: "Auto relogin",
            rows: true,
            panel: Rc::new(move |_, window, cx| {
                let relogin = Relogin {
                    automation: automation.clone(),
                    status: status(&connection),
                    servers: servers.clone(),
                    inputs: inputs.clone(),
                };
                relogin_panel(relogin, &WeakEntity::new_invalid(), window, cx)
            }),
        }
    }

    #[test]
    fn snapshot_relogin() {
        let few = || ["Artix", "Twilly", "Yorumi"].map(String::from).to_vec();
        snapshot("game-relogin", 400.0, move |cx| {
            relogin_fixture(false, few(), cx)
        });
        snapshot("game-relogin-advanced", 400.0, |cx| {
            relogin_fixture(true, Vec::new(), cx)
        });
        snapshot("game-relogin-stopped", 400.0, move |cx| {
            let gave_up = ConnectionStatus::Disconnected(auto_relogin::Relogin::GaveUp(
                "login didn't reach server selection".into(),
            ));
            relogin_scene_in(gave_up, false, few(), GameBarInputs::new(cx))
        });
        for (name, keys) in [
            ("game-relogin-focus-server", &["down", "down"][..]),
            ("game-relogin-focus-delay", &["down", "down", "down"][..]),
        ] {
            mira_ui::snapshot_after(
                name,
                gpui::size(px(500.0), px(260.0)),
                keys,
                move |_, cx| {
                    let scene = relogin_fixture(false, few(), cx);
                    cx.new(|_| scene)
                },
            );
        }
        let many = || {
            [
                "Alteon",
                "Artix",
                "Espada",
                "Galanoth",
                "Gravelyn",
                "Safiria",
                "Sepulchure",
                "Sir Ver",
                "Swordhaven (EU)",
                "Twig",
                "Twilly",
                "Yokai (SEA)",
                "Yorumi",
            ]
            .map(String::from)
            .to_vec()
        };
        mira_ui::snapshot_with(
            "game-relogin-servers",
            gpui::size(px(560.0), px(460.0)),
            move |_, cx| {
                let scene = relogin_fixture(false, many(), cx);
                cx.new(|_| scene)
            },
            |cx, window| mira_ui::mouse_down(cx, window, gpui::MouseButton::Left, 150.0, 102.0),
        );
    }

    struct Bars(fn() -> Vec<Bar>, WeakEntity<PlayerView>);

    impl gpui::Render for Bars {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let layout = theme.layout;
            v_flex()
                .size_full()
                .gap(layout.space(2.0))
                .bg(theme.card)
                .window_text(&theme)
                .children((self.0)().into_iter().enumerate().map(|(index, bar)| {
                    div().id(("bar", index)).bg(theme.background).child(menubar(
                        bar,
                        self.1.clone(),
                        cx,
                    ))
                }))
        }
    }

    #[test]
    fn the_bar_fits_its_narrowest_width_at_every_text_size() {
        let widths: Rc<std::cell::RefCell<Vec<(Pixels, Pixels)>>> = Rc::default();
        let measured = widths.clone();
        mira_ui::snapshot("game-bar-fit", gpui::size(px(10.0), px(10.0)), |_, cx| {
            let measured = measured.clone();
            cx.new(|_| Measure(measured))
        });
        assert!(!widths.borrow().is_empty());
        for (needed, narrowest) in widths.borrow().iter() {
            assert!(needed <= narrowest, "{needed} is wider than {narrowest}");
        }
    }

    struct Measure(Rc<std::cell::RefCell<Vec<(Pixels, Pixels)>>>);

    impl gpui::Render for Measure {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let measured = self.0.clone();
            use gpui::AvailableSpace;
            gpui::canvas(
                move |_, window, cx| {
                    let theme = cx.theme().clone();
                    let states = |(font, body): (SharedString, u8)| {
                        [
                            (ScriptControl::Stopping("hunt.ts".into()), false),
                            (ScriptControl::Start(Some("hunt.ts".into())), true),
                        ]
                        .map(|(script, loading_options)| {
                            (font.clone(), body, script, loading_options)
                        })
                    };
                    let fonts = [theme.font_family.clone(), "Menlo".into()];
                    let texts = fonts
                        .into_iter()
                        .flat_map(|font| (11..=16).map(move |body| (font.clone(), body)));
                    for (font, body, script, loading_options) in texts.flat_map(states) {
                        let shown = cx.global_mut::<Theme>();
                        shown.font_family = font;
                        shown.typography = mira_ui::theme::Typography::sized(f32::from(body));
                        let bar = Bar {
                            lite: false,
                            switchable: true,
                            inset: px(6.0),
                            activity: None,
                            available: true,
                            live: true,
                            relogin: true,
                            login_captured: true,
                            relogin_detail: None,
                            attack: true,
                            script,
                            asking_inputs: false,
                            can_load: true,
                            can_edit: true,
                            loading_options,
                            toggle_panel: None,
                        };
                        let needed = div()
                            .window_text(cx.theme())
                            .child(menubar(bar, WeakEntity::new_invalid(), cx))
                            .into_any_element()
                            .layout_as_root(
                                gpui::size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                                window,
                                cx,
                            )
                            .width;
                        measured
                            .borrow_mut()
                            .push((needed, min_width(window, cx.theme())));
                    }
                    cx.set_global(theme);
                },
                |_, _, _, _| {},
            )
        }
    }

    #[test]
    fn snapshot_bar() {
        mira_ui::snapshot("game-bar", gpui::size(px(900.0), px(346.0)), |_, cx| {
            cx.new(|_| {
                Bars(
                    || {
                        let bar = |relogin, relogin_detail, attack, script| Bar {
                            lite: false,
                            switchable: true,
                            inset: px(84.0),
                            available: true,
                            live: true,
                            relogin,
                            login_captured: true,
                            relogin_detail,
                            attack,
                            activity: matches!(script, ScriptControl::Stop(_))
                                .then(|| "18/50 Bone Dust".into()),
                            script,
                            asking_inputs: false,
                            can_load: true,
                            can_edit: true,
                            loading_options: false,
                            toggle_panel: None,
                        };
                        let now = Instant::now();
                        let countdown = Countdown {
                            from: now - std::time::Duration::from_secs(2),
                            until: now + std::time::Duration::from_secs(3),
                        };
                        vec![
                            bar(false, None, false, ScriptControl::Start(None)),
                            Bar {
                                loading_options: true,
                                ..bar(
                                    true,
                                    None,
                                    true,
                                    ScriptControl::Start(Some("Daily.cs".into())),
                                )
                            },
                            bar(
                                true,
                                Some(Detail::Counting("Waiting".into(), countdown)),
                                true,
                                ScriptControl::Stop("hunt.ts".into()),
                            ),
                            Bar {
                                lite: true,
                                ..bar(
                                    true,
                                    Some(Detail::Working("Attempt 2 of 3".into())),
                                    true,
                                    ScriptControl::Stop("hunt.ts".into()),
                                )
                            },
                            bar(
                                true,
                                Some(Detail::Stopped),
                                false,
                                ScriptControl::Start(Some("hunt.ts".into())),
                            ),
                            bar(true, None, true, ScriptControl::Stopping("hunt.ts".into())),
                            Bar {
                                live: false,
                                switchable: false,
                                login_captured: false,
                                ..bar(false, None, false, ScriptControl::Start(None))
                            },
                        ]
                    },
                    WeakEntity::new_invalid(),
                )
            })
        });
    }

    #[test]
    fn snapshot_jump() {
        snapshot("game-jump-loading", 180.0, |_| Scene {
            title: "Jump",
            rows: false,
            panel: Rc::new(|close, window, cx| {
                jump_panel(
                    Err("Loading cells…"),
                    0,
                    &WeakEntity::new_invalid(),
                    close,
                    window,
                    cx,
                )
            }),
        });
        snapshot("game-jump", 420.0, |_| {
            let location = JumpList {
                cell: "r16".into(),
                pad: "Left".into(),
                cells: (1..=24).map(|cell| format!("r{cell}")).collect(),
                cell_pads: ["Left".into(), "Right".into()].into(),
            };
            Scene {
                title: "Jump",
                rows: false,
                panel: Rc::new(move |close, window, cx| {
                    jump_panel(
                        Ok(location.clone()),
                        0,
                        &WeakEntity::new_invalid(),
                        close,
                        window,
                        cx,
                    )
                }),
            }
        });
    }
}
