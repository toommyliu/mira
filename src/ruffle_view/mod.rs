mod account;
mod account_card;
mod client;
mod clock;
mod core_bots;
mod environment;
mod form;
mod game_bar;
mod input;
mod inputs_dialog;
mod inputs_form;
mod jobs;
mod launches;
mod loader_grabber;
mod log_page;
mod manager;
mod menu;
mod package_dialogs;
mod packet_lines;
mod packet_log;
mod packets;
mod profile_form;
mod profiles;
mod queue;
mod requests;
mod script;
mod script_dialog;
mod script_form;
mod script_log;
mod script_names;
mod scripts;
mod shown_tab;
mod stats;
mod text_input;
mod tools;

#[path = "macos.rs"]
mod native;

use std::{
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use crate::{
    accounts::AccountId,
    automation::{
        auto_attack, auto_relogin, game_settings, scripts::Settings as ScriptOptions,
        settings::Automation,
    },
    characters::{self, Options},
    ruffle::{
        Msg, Output, Runtime, Surface,
        context_menu::MenuSelection,
        extras,
        view::{Edit, StageFit, ViewEvent, Viewport},
    },
};
use account_card::Glance;
use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, DispatchPhase, Entity, FocusHandle,
    Focusable, Hitbox, HitboxBehavior, InteractiveElement as _, IntoElement, KeyDownEvent,
    KeyUpEvent, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Render, Role, ScrollEvent, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Button, Spinner,
        button::{self, Variant},
        text_field,
    },
    v_flex,
};
use native::NativeView;
use ruffle_core::backend::ui::MouseCursor;

pub(crate) use account::{Changed, Identified, Login, ScriptState, Summary, Updated};
#[cfg(test)]
pub(crate) use account::{Character, Place};
pub(crate) use client::{
    Attention, Client, CloseSession, OpenClient, SessionsChanged, Tab, ToggleGrid, ToggleSidebar,
    bar_title, bind_keys, clients, drag_area, init as init_client, log_in, open_launch_window,
    open_tabs, show as show_client, tabs, window_bar,
};
pub(crate) use game_bar::{
    GameOption, OpenBank, OpenJump, ToggleAutoAttack, ToggleInterfaceRendering,
    ToggleMinimalRendering, ToggleOption, ToggleOptionsMenu, ToggleScript,
};
pub(crate) use inputs_form::read as read_inputs;
#[cfg(test)]
pub(crate) use jobs::ScriptStatus;
pub(crate) use jobs::{ScriptPhase, Shown};
#[cfg(test)]
use manager::setup_at_work;
#[cfg(test)]
pub(crate) use manager::start_saved_setup;
pub(crate) use manager::{
    Conflicts as SetupConflicts, Manager, OpenManager, Reached, Runs as SetupRuns,
    Start as SetupStart, Unstartable, begin_saved_setup, join_saved_setup, open as open_manager,
    open_manager_entity, prepare_saved_setup, saved_setups, setup_activity, setup_done,
    stop_accounts, stop_saved_setup,
};
pub(crate) use profiles::{
    OpenCombatProfiles, bind_keys as bind_profile_keys, open as open_combat_profiles,
};
pub(crate) use script::{Unready, ready_to_run};
pub(crate) use script_log::{Cursor as LogCursor, Line as LogLine, Page as LogPage, ScriptLog};
pub(crate) use script_names::{Names as ScriptNames, name as script_name};
#[cfg(any(test, feature = "storyboard"))]
pub(crate) use scripts::board as scripts_board;
pub(crate) use scripts::{LoadScript, runnable_scripts};
pub(crate) use shown_tab::Target;
pub(crate) use tools::{OpenTool, Tool, init as init_tools};

const UNFOCUSED_FRAME: std::time::Duration =
    std::time::Duration::from_millis(1000 / game_settings::BACKGROUND_FPS as u64);

enum TabRequest {
    Select,
    ShowSingle,
    Close,
    CancelLogin,
    Return {
        account: AccountId,
        asked: jobs::Queue,
    },
}

impl gpui::EventEmitter<TabRequest> for RuffleView {}

// Release the rest of a layout if one player is still preparing its drawable.
const FRAME_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

enum Display {
    Hidden,
    Waiting {
        viewport: Viewport,
        interim: Option<Surface>,
        late: bool,
        _task: gpui::Task<()>,
    },
    Ready {
        surface: Surface,
        attached: bool,
    },
    Unavailable(Viewport),
}

impl Display {
    fn target(&self, bounds: Bounds<Pixels>) -> (Option<Bounds<Pixels>>, Option<&Surface>) {
        match self {
            Self::Hidden | Self::Unavailable(_) | Self::Waiting { late: true, .. } => (None, None),
            Self::Waiting { interim, .. } => (Some(bounds), interim.as_ref()),
            Self::Ready { surface, .. } => (Some(bounds), Some(surface)),
        }
    }
}

// A reply can already be buffered when its player fails. Treat it as a
// closed channel even if the exit notification hasn't reached GPUI yet.
struct PlayerReply<T> {
    receiver: async_channel::Receiver<T>,
    exit: crate::ruffle::PlayerExit,
}

impl<T> PlayerReply<T> {
    async fn recv(self) -> Result<T, async_channel::RecvError> {
        let reply = self.receiver.recv().await?;
        if self.exit.stopped() {
            return Err(async_channel::RecvError);
        }
        Ok(reply)
    }
}

pub struct RuffleView {
    session: Runtime,
    span: tracing::Span,
    loading: Loading,
    tiled: bool,
    selected: bool,
    stats: Option<crate::ruffle::stats::Report>,
    stats_placement: stats::Placement,
    player_bounds: Bounds<Pixels>,
    game_size: Size<Pixels>,
    display: Display,
    covering_minimal: bool,
    stage: Option<StageFit>,
    native: NativeView,
    focus: FocusHandle,
    hovered: bool,
    mouse: input::Mouse,
    cursor: MouseCursor,
    marked: Option<Range<usize>>,
    modifiers: gpui::Modifiers,
    automation: Automation,
    packets: Entity<packet_log::PacketLog>,
    settings_account: Option<AccountId>,
    extras: Rc<extras::Store>,
    auto_relogin: auto_relogin::Phase,
    login_captured: bool,
    servers: Vec<String>,
    bar: game_bar::BarState,
    bar_layout: client::BarLayout,
    script: script::Script,
    script_log: Entity<script_log::ScriptLog>,
    account: Option<account::Link>,
    status: Result<Option<crate::automation::sign_in::Status>, String>,
    seat: crate::roster::Seat,
    full_screen: bool,
    control_revision: u64,
    _subscriptions: [Subscription; 5],
    _quit: Subscription,
    outputs: Option<gpui::Task<()>>,
}

impl RuffleView {
    pub fn new(
        storage: crate::shared_objects::PlayerStorage,
        device: reqwest::header::HeaderValue,
        armies: crate::army::Armies,
        roster: &crate::roster::Roster,
        extras: Rc<extras::Store>,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<Entity<RuffleView>> {
        let mut native = NativeView::attach(window)?;
        let (exit, exited) = tokio::sync::oneshot::channel();
        let (outputs_tx, outputs) = async_channel::unbounded();
        let (captured_tx, captured) = crate::automation::packets::pending();
        let (stats_tx, stats) = tokio::sync::watch::channel(None);
        let automation = Automation::default();
        let seat = roster.seat();
        static SESSIONS: AtomicU64 = AtomicU64::new(1);
        // At error level the span stays enabled under any filter, so every event names its session.
        let span = tracing::error_span!("session", id = SESSIONS.fetch_add(1, Ordering::Relaxed));
        let preferences = crate::settings::player(cx);
        let folder = storage.folder.clone();
        let (session, worker) = Runtime::spawn(
            preferences,
            storage,
            device,
            exit,
            outputs_tx,
            captured_tx,
            stats_tx,
            Automation::clone(&automation),
            extras.watch(),
            crate::combat_profiles::watch(cx),
            armies,
            seat.viewer(),
            span.clone(),
        )?;
        worker.track(
            native.player_view(),
            session.until_stop().map(|running| (folder, running)),
            cx,
        );
        let inbox = session.inbox();
        native.connect_frames(move |shown_at| inbox.request_frame(shown_at));
        let inbox = session.inbox();
        let occlusion = Automation::clone(&automation);
        native.connect_visibility(move |visible| {
            occlusion.set_occluded(!visible);
            inbox.post(Msg::View(ViewEvent::Visible(visible)));
        });
        let relogin_changes = automation.watch_auto_relogin();
        let mut game_changes = automation.watch_game_settings();
        let frame_rate_changes = automation.watch_frame_rate();
        let quest_changes = automation.watch_quests();
        let drop_changes = automation.watch_drops();
        let boost_changes = automation.watch_boosts();
        let mut script_option_changes = automation.watch_scripts();
        Ok(cx.new(|cx| {
            notify_on_change(quest_changes, cx);
            notify_on_change(drop_changes, cx);
            notify_on_change(boost_changes, cx);
            notify_on_change(relogin_changes, cx);
            cx.spawn(async move |this, cx| {
                while game_changes.changed().await.is_ok() {
                    if this
                        .update(cx, |this: &mut Self, cx| {
                            this.sync_minimal_state();
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            notify_on_change(frame_rate_changes, cx);
            cx.spawn(async move |this, cx| {
                while script_option_changes.changed().await.is_ok() {
                    if this
                        .update(cx, |this: &mut Self, cx| {
                            if let Some(account) = &this.settings_account {
                                let options = this.automation.scripts();
                                characters::change(account, cx, |settings| {
                                    settings.scripts = options
                                });
                            }
                            this.changed(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            let packets =
                cx.new(|cx| packet_log::PacketLog::new(captured, session.exit.clone(), cx));
            let outputs =
                Self::watch_player(session.exit.clone(), exited, outputs, stats, window, cx);
            let full_screen = window.is_fullscreen();
            session.set_full_screen(full_screen);
            let focus = cx.focus_handle();
            let subscriptions = [
                cx.observe_global::<crate::combat_profiles::Store>(|this: &mut Self, cx| {
                    this.follow_moved_profile(cx);
                    cx.notify();
                }),
                cx.on_focus(&focus, window, |this: &mut Self, window, _| {
                    this.session
                        .send(ViewEvent::Focus(window.is_window_active()));
                    let held = if window.is_window_active() {
                        menu::modifiers()
                    } else {
                        Default::default()
                    };
                    for event in input::modifier_keys(this.modifiers, held) {
                        this.session.send(event);
                    }
                    this.modifiers = held;
                }),
                cx.on_blur(&focus, window, |this: &mut Self, _, _| {
                    this.session.send(ViewEvent::Focus(false));
                    this.session.release_keys();
                    this.modifiers = Default::default();
                }),
                cx.observe_window_bounds(window, |this: &mut Self, window, _| {
                    let full = window.is_fullscreen();
                    if this.full_screen != full {
                        this.full_screen = full;
                        this.session.set_full_screen(full);
                    }
                }),
                cx.observe_window_activation(window, |this: &mut Self, window, _| {
                    this.session.send(ViewEvent::Focus(
                        window.is_window_active() && this.focus.is_focused(window),
                    ));
                    this.throttle(window);
                    if !window.is_window_active() {
                        this.modifiers = Default::default();
                    }
                }),
            ];
            Self {
                session,
                span,
                loading: Loading::Started,
                tiled: false,
                selected: false,
                stats: None,
                stats_placement: stats::Placement::default(),
                player_bounds: Bounds::default(),
                game_size: Size::default(),
                display: Display::Hidden,
                covering_minimal: false,
                stage: None,
                native,
                focus,
                hovered: false,
                mouse: input::Mouse::default(),
                cursor: MouseCursor::Arrow,
                marked: None,
                modifiers: Default::default(),
                automation,
                packets,
                settings_account: None,
                extras,
                auto_relogin: auto_relogin::Phase::Off,
                login_captured: false,
                servers: Vec::new(),
                bar: game_bar::BarState::new(window, cx),
                bar_layout: client::BarLayout::default(),
                script: script::Script::default(),
                script_log: cx.new(script_log::ScriptLog::new),
                account: None,
                status: Ok(None),
                seat,
                full_screen,
                control_revision: 0,
                _subscriptions: subscriptions,
                _quit: Self::stop_on_quit(cx),
                outputs: Some(outputs),
            }
        }))
    }

    fn watch_player(
        exit: crate::ruffle::PlayerExit,
        mut exited: tokio::sync::oneshot::Receiver<anyhow::Result<crate::ruffle::Shutdown>>,
        outputs: async_channel::Receiver<Output>,
        mut stats: tokio::sync::watch::Receiver<Option<crate::ruffle::stats::Report>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        let stats_exit = exit.clone();
        let stats = cx.spawn(async move |this, cx| {
            while stats.changed().await.is_ok() {
                if stats_exit.stopped() {
                    break;
                }
                let report = *stats.borrow_and_update();
                if this
                    .update(cx, |this: &mut Self, cx| {
                        this.stats = report;
                        if this.selected || this.tiled {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let listen = async {
                while let Ok(output) = outputs.recv().await {
                    if exit.stopped() {
                        break;
                    }
                    let menu = match output {
                        Output::Menu(menu) => menu,
                        Output::Beep => {
                            objc2_app_kit::NSBeep();
                            continue;
                        }
                        Output::Link(url) => {
                            if this
                                .update(cx, |_: &mut Self, cx| cx.open_url(url.as_str()))
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::FrameClock(enabled) => {
                            if this
                                .update(cx, |this: &mut Self, _| {
                                    this.native.set_frame_clock(enabled)
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::AutoRelogin(report) => {
                            if this
                                .update(cx, |this: &mut Self, cx| {
                                    match report {
                                        auto_relogin::Report::Phase(phase) => {
                                            this.auto_relogin = phase;
                                            cx.emit(Updated);
                                        }
                                        auto_relogin::Report::Servers(servers) => {
                                            this.servers = servers
                                        }
                                        auto_relogin::Report::LoginCaptured => {
                                            this.login_captured = true
                                        }
                                    }
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::Loading(_) | Output::Loaded => {
                            let loaded = matches!(output, Output::Loaded);
                            let loading = match output {
                                Output::Loading(percent) => Loading::Percent(percent),
                                _ => Loading::Done,
                            };
                            if cx
                                .update(|window, cx| {
                                    if loaded {
                                        native::present_next_frame_with_players(window);
                                    }
                                    this.update(cx, |this: &mut Self, cx| {
                                        this.loading = loading;
                                        this.changed(cx);
                                    })
                                })
                                .and_then(|updated| updated)
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::Location(arrival) => {
                            if this
                                .update(cx, |this: &mut Self, cx| {
                                    let identity = this.bar.located(arrival);
                                    cx.emit(Updated);
                                    if this.identified(identity, cx) {
                                        this.changed(cx);
                                    } else {
                                        this.publish_status(cx);
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::SignIn(status) => {
                            if this
                                .update(cx, |this: &mut Self, cx| this.signed_in(status, cx))
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::Watchdog(fired) => {
                            if this
                                .update(cx, |this: &mut Self, cx| this.watchdog_fired(fired, cx))
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::Cursor(cursor) => {
                            if this
                                .update(cx, |this: &mut Self, cx| {
                                    this.cursor = cursor;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::FullScreen(full) => {
                            if cx
                                .update(|window, _| {
                                    if window.is_fullscreen() != full {
                                        window.toggle_fullscreen();
                                    }
                                })
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        Output::Stage(stage) => {
                            if cx
                                .update(|window, cx| {
                                    native::present_next_frame_with_players(window);
                                    this.update(cx, |this: &mut Self, cx| {
                                        this.stage = stage;
                                        cx.notify();
                                    })
                                })
                                .and_then(|updated| updated)
                                .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                    };
                    let Ok((view, input_view, extras)) = this.update(cx, |this: &mut Self, _| {
                        let (view, input_view) = this.native.menu_views();
                        (view, input_view, this.extras.get())
                    }) else {
                        break;
                    };
                    let (smooth_motion, stats) = (menu.smooth_motion, menu.stats);
                    let selection = menu::show(view, menu, extras).await;
                    if exit.stopped() {
                        break;
                    }
                    menu::sync_modifiers(&input_view);
                    if cx
                        .update(|window, cx| {
                            this.update(cx, |this, cx| {
                                match selection {
                                    Some(MenuSelection::Extra(extra)) => {
                                        crate::settings::set_extras(this.extras.toggle(extra), cx);
                                    }
                                    Some(MenuSelection::SmoothMotion) => {
                                        crate::settings::change_player(cx, |player| {
                                            player.smooth_motion = !smooth_motion;
                                        });
                                    }
                                    Some(MenuSelection::Stats) => {
                                        crate::settings::change_player(cx, |player| {
                                            player.performance_stats = !stats;
                                        });
                                    }
                                    _ => {}
                                }
                                this.session.close_menu(selection);
                                this.restore_modifiers(window);
                            })
                        })
                        .and_then(|updated| updated)
                        .is_err()
                    {
                        break;
                    }
                }
            };
            let result = tokio::select! {
                biased;
                exit = &mut exited => exit,
                () = listen => exited.await,
            };
            drop(stats);
            let error = match result {
                Ok(Ok(_)) => return,
                Ok(Err(error)) => error.to_string(),
                Err(_) => crate::ruffle::UNEXPECTED_EXIT.into(),
            };
            let _ = this.update(cx, |this, cx| this.player_failed(error, cx));
        })
    }

    pub(crate) fn player_running(&self) -> bool {
        !self.session.exit.stopped()
    }

    fn ensure_player(&mut self, cx: &mut Context<Self>) -> bool {
        if self.session.closing() || self.status.is_err() {
            return false;
        }
        if let Some(error) = self.session.exit.failure() {
            self.player_failed(error.to_owned(), cx);
            return false;
        }
        true
    }

    fn player_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if self.status.is_err() {
            return;
        }
        self.session.exit.fail(error);
        let Some(error) = self.session.exit.failure().map(str::to_owned) else {
            return;
        };
        if let Some(entry) = self.script.disable(cx) {
            self.log_run(&entry, script_log::Event::PlayerFailed(error.clone()), cx);
        }
        self.status = Err(error);
        self.bar.located(None);
        self.bar.identified(None);
        self.auto_relogin = auto_relogin::Phase::Off;
        self.login_captured = false;
        self.automation.set_online(false);
        self.automation.set_capture(false);
        self.packets.update(cx, |log, _| log.stop_capture());
        self.automation
            .update_spammer(|settings| settings.enabled = false);
        self.automation.report_spammer(Default::default());
        self.native.set_frame_clock(false);
        self.display = Display::Hidden;
        self.stats = None;
        self.cursor = MouseCursor::Arrow;
        cx.emit(TabRequest::CancelLogin);
        if self.closing() {
            cx.emit(TabRequest::Close);
        }
        self.changed(cx);
    }

    fn command(&self, command: crate::ruffle::Command) {
        if self.player_running() {
            self.session.command(command);
        }
    }

    fn request<T>(
        &self,
        build: impl FnOnce(async_channel::Sender<T>) -> crate::ruffle::Command,
    ) -> PlayerReply<T> {
        let (reply, receiver) = async_channel::bounded(1);
        self.command(build(reply));
        PlayerReply {
            receiver,
            exit: self.session.exit.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn detached(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (_, captured) = crate::automation::packets::pending();
        let session = Runtime::detached();
        let packets = cx.new(|cx| packet_log::PacketLog::new(captured, session.exit.clone(), cx));
        Self {
            session,
            span: tracing::Span::none(),
            loading: Loading::Done,
            tiled: false,
            selected: false,
            stats: None,
            stats_placement: stats::Placement::default(),
            player_bounds: Bounds::default(),
            game_size: Size::default(),
            display: Display::Hidden,
            covering_minimal: false,
            stage: None,
            native: NativeView::detached(),
            focus: cx.focus_handle(),
            hovered: false,
            mouse: input::Mouse::default(),
            cursor: MouseCursor::Arrow,
            marked: None,
            modifiers: Default::default(),
            automation: Automation::default(),
            packets,
            settings_account: None,
            extras: Rc::new(extras::Store::new(Default::default())),
            auto_relogin: auto_relogin::Phase::Off,
            login_captured: false,
            servers: Vec::new(),
            bar: game_bar::BarState::new(window, cx),
            bar_layout: client::BarLayout::default(),
            script: script::Script::default(),
            script_log: cx.new(script_log::ScriptLog::new),
            account: None,
            status: Ok(None),
            seat: crate::roster::Roster::default().seat(),
            full_screen: false,
            control_revision: 0,
            _subscriptions: std::array::from_fn(|_| Subscription::new(|| {})),
            _quit: Self::stop_on_quit(cx),
            outputs: None,
        }
    }

    fn stop_on_quit(cx: &Context<Self>) -> Subscription {
        cx.on_app_quit(|this, _| {
            this.shutdown();
            async {}
        })
    }

    fn shutdown(&mut self) {
        if self.session.closing() {
            return;
        }
        self.outputs = None;
        self.settings_account = None;
        self.script = script::Script::default();
        self.session.stop();
        self.seat.publish(None);
        self.display = Display::Hidden;
        self.native.detach();
    }

    pub(super) fn bar(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        game_bar::bar(self, cx).into_any_element()
    }

    fn present(&mut self, tiled: bool, active: bool, window: &Window, cx: &mut Context<Self>) {
        self.tiled = tiled;
        self.selected = active;
        if !(self.tiled || self.selected) {
            self.hide();
        }
        self.throttle(window);
        cx.notify();
    }

    fn throttle(&self, window: &Window) {
        let focused = self.selected && window.is_window_active();
        self.automation.set_unfocused(!focused);
        self.session
            .send(ViewEvent::Throttle((!focused).then_some(UNFOCUSED_FRAME)));
    }

    fn minimal(&self) -> bool {
        self.automation.minimal_rendering()
    }

    fn hide(&mut self) {
        if !matches!(self.display, Display::Hidden) {
            self.display = Display::Hidden;
            self.session.hide();
        }
    }

    fn sync_minimal_state(&mut self) {
        if self.minimal() {
            self.hide();
            self.covering_minimal = true;
        } else if self.covering_minimal
            && (self.status.is_err()
                || !matches!(self.loading, Loading::Done)
                || self.pointer_ready())
        {
            self.covering_minimal = false;
        }
    }

    fn pointer_ready(&self) -> bool {
        matches!(&self.display, Display::Ready {surface, attached: true}
            if !self.native.needs_apply(Some(self.player_bounds), Some(surface)))
    }

    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(viewport) = input::viewport(bounds, window.scale_factor()) else {
            self.hide();
            return true;
        };
        if self.minimal() || !matches!(self.loading, Loading::Done) || self.status.is_err() {
            self.hide();
            self.session.resize(viewport);
            return true;
        }
        let interim = match &self.display {
            Display::Ready { surface, .. } if surface.viewport == viewport => return true,
            Display::Unavailable(failed) if *failed == viewport => return true,
            Display::Waiting {
                viewport: pending,
                late,
                ..
            } if *pending == viewport => return *late,
            Display::Waiting { late: false, .. } if self.native.in_live_resize() => return false,
            Display::Ready { surface, .. } if self.native.in_live_resize() => Some(surface.clone()),
            _ => None,
        };
        let frame = self.session.prepare_frame(viewport);
        self.display = Display::Waiting {
            viewport,
            interim,
            late: false,
            _task: cx.spawn_in(window, async move |this, cx| {
                use futures::future::{Either, select};
                let timeout = cx.background_executor().timer(FRAME_GRACE);
                let result = match select(frame, timeout).await {
                    Either::Left((result, _)) => result,
                    Either::Right((_, frame)) => {
                        let _ = this.update(cx, |view, cx| {
                            if let Display::Waiting { late, .. } = &mut view.display {
                                *late = true;
                                cx.notify();
                            }
                        });
                        frame.await
                    }
                };
                let _ = cx.update(|window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.display = match result {
                            Ok(surface) => Display::Ready {
                                surface,
                                attached: false,
                            },
                            Err(_) => Display::Unavailable(viewport),
                        };
                        native::present_next_frame_with_players(window);
                        cx.notify();
                    });
                });
            }),
        };
        false
    }

    fn needs_native_apply(&self) -> bool {
        let (bounds, ready) = self.display.target(self.player_bounds);
        matches!(
            self.display,
            Display::Ready {
                attached: false,
                ..
            }
        ) || (bounds.is_none() && self.hovered)
            || self.native.needs_apply(bounds, ready)
    }

    fn unmount(&mut self) {
        if self.hovered {
            self.session.send(ViewEvent::MouseLeave);
            self.hovered = false;
        }
        self.native.apply(None, None);
    }

    fn apply_native_layout(&mut self) {
        let (bounds, ready) = self.display.target(self.player_bounds);
        if bounds.is_some() {
            self.native.apply(bounds, ready);
            if let Display::Ready { attached, .. } = &mut self.display
                && !*attached
            {
                *attached = true;
                self.session.show();
            }
        } else {
            self.unmount();
        }
    }

    fn seed_layout(&mut self, area: Bounds<Pixels>, window: &Window) {
        let bounds = self.layout(area, window);
        if let Some(viewport) = input::viewport(bounds, window.scale_factor()) {
            self.session.resize(viewport);
        }
    }

    fn layout(&mut self, area: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
        self.game_size = area.size;
        self.player_bounds = input::stage_bounds(area, self.stage, window.scale_factor());
        self.player_bounds
    }

    fn use_account_settings(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if self.settings_account.as_ref() == Some(&account) {
            return;
        }
        let settings = characters::get(&account, cx);
        settings.options.apply_to(&self.automation);
        self.automation
            .update_scripts(|scripts| *scripts = settings.scripts);
        self.settings_account = Some(account);
        cx.notify();
    }

    fn save_options(&self, edit: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        if let Some(account) = &self.settings_account {
            characters::change(account, cx, |settings| edit(&mut settings.options));
        }
    }

    pub(super) fn change_script_options(&self, edit: impl FnOnce(&mut ScriptOptions)) {
        if self.settings_account.is_some() {
            self.automation.update_scripts(edit);
        }
    }

    fn change_auto_relogin(
        &mut self,
        change: impl FnOnce(&mut auto_relogin::Settings),
        cx: &mut Context<Self>,
    ) {
        let relogin = self.automation.update_auto_relogin(change);
        self.save_options(|options| options.relogin = relogin, cx);
        cx.notify();
    }

    fn restore_modifiers(&mut self, window: &mut Window) {
        self.modifiers = if window.is_window_active() && self.focus.is_focused(window) {
            menu::modifiers()
        } else {
            Default::default()
        };
        for event in input::modifier_keys(Default::default(), self.modifiers) {
            self.session.send(event);
        }
        window.refresh();
    }

    fn change_auto_attack(
        &mut self,
        change: impl FnOnce(&mut auto_attack::Settings),
        cx: &mut Context<Self>,
    ) {
        let attack = self.automation.update_auto_attack(change);
        self.save_options(|options| options.auto_attack_profile = attack.profile, cx);
        cx.notify();
    }

    fn follow_moved_profile(&mut self, cx: &mut Context<Self>) {
        let store = cx.global::<crate::combat_profiles::Store>();
        if let Some(name) = self.automation.auto_attack().profile
            && let Some(to) = store.moved_to(&name)
        {
            self.automation
                .update_auto_attack(|settings| settings.profile = to);
        }
    }

    fn change_game_settings(
        &mut self,
        change: impl FnOnce(&mut game_settings::Settings) + Clone,
        cx: &mut Context<Self>,
    ) {
        let game = self.automation.update_game_settings(change);
        self.save_options(|options| options.game = game, cx);
        cx.notify();
    }

    fn change_frame_rate(&mut self, fps: u32, cx: &mut Context<Self>) {
        if let Some(fps) = self.automation.set_frame_rate(fps) {
            self.save_options(|options| options.frame_rate = Some(fps), cx);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = input::key(&event.keystroke) {
            if Edit::of(key).is_some() {
                cx.stop_propagation();
            }
            self.session.send(ViewEvent::KeyDown(key));
        }
    }

    fn edit(&mut self, edit: Edit) {
        self.session.send(ViewEvent::Edit(edit));
    }

    fn key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(key) = input::key(&event.keystroke) {
            self.session.send(ViewEvent::KeyUp(key));
        }
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        for event in input::modifier_keys(self.modifiers, event.modifiers) {
            self.session.send(event);
        }
        self.modifiers = event.modifiers;
    }
}

fn notify_on_change<T: Send + Sync + 'static>(
    mut changes: tokio::sync::watch::Receiver<T>,
    cx: &mut Context<RuffleView>,
) {
    cx.spawn(async move |this, cx| {
        while changes.changed().await.is_ok() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
}

fn paint(this: Entity<RuffleView>, hitbox: Hitbox, window: &mut Window, cx: &mut App) {
    let cursor = match this.read(cx).cursor {
        MouseCursor::Arrow => CursorStyle::Arrow,
        MouseCursor::Hand => CursorStyle::PointingHand,
        MouseCursor::IBeam => CursorStyle::IBeam,
        MouseCursor::Grab => CursorStyle::OpenHand,
    };
    window.set_cursor_style(cursor, &hitbox);
    window.handle_input(
        &this.read(cx).focus,
        text_input::TextInput::new(hitbox.bounds, this.clone()),
        cx,
    );
    let down_view = this.clone();
    let down_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && down_hitbox.is_hovered(window) {
            if !down_view.read(cx).pointer_ready() {
                down_view.update(cx, |this, _| this.mouse.swallow(event.button));
                return;
            }
            if event.button != gpui::MouseButton::Right {
                window.capture_pointer(down_hitbox.id);
            }
            down_view.update(cx, |this, cx| {
                window.focus(&this.focus, cx);
                this.hovered = true;
                match this.mouse.down(event, down_hitbox.origin) {
                    input::Press::Game(event) => this.session.send(event),
                    input::Press::ShowSingle => cx.emit(TabRequest::ShowSingle),
                }
            });
        }
    });
    let up_view = this.clone();
    let up_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            up_view.update(cx, |this, _| {
                let over_game = up_hitbox.is_hovered(window) && this.pointer_ready();
                if let Some(event) = this.mouse.up(event, up_hitbox.origin, over_game) {
                    this.session.send(event);
                }
            });
        }
    });
    let move_view = this.clone();
    let move_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let hovered = move_hitbox.is_hovered(window);
        move_view.update(cx, |this, _| {
            let captured = this.mouse.dragging(event.pressed_button);
            let hovered = hovered && this.pointer_ready();
            if hovered || captured {
                this.session.send(ViewEvent::MouseMove(input::point(
                    event.position,
                    move_hitbox.origin,
                )));
            } else if this.hovered {
                this.session.send(ViewEvent::MouseLeave);
            }
            this.hovered = hovered || captured;
        });
    });
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
            this.update(cx, |this, _| {
                if this.pointer_ready() {
                    this.session.send(ViewEvent::Wheel(input::wheel(
                        event.delta,
                        window.scale_factor(),
                    )));
                }
            });
        }
    });
}

#[derive(Clone, Copy)]
enum Loading {
    Started,
    Percent(u8),
    Done,
}

const LOADING_SPINNER: Pixels = px(24.0);

fn loading(
    loading: Loading,
    area: Size<Pixels>,
    window: &Window,
    theme: &Theme,
) -> impl IntoElement {
    let typography = theme.typography;
    let gap = theme.space(4.0);
    let label: gpui::SharedString = match loading {
        Loading::Percent(percent) => format!("Loading {percent}%").into(),
        Loading::Started | Loading::Done => "Loading".into(),
    };
    let labeled = LOADING_SPINNER + gap + typography.secondary_line <= area.height
        && text_width(
            &label,
            typography.secondary,
            gpui::FontWeight::NORMAL,
            window,
            theme,
        ) <= area.width;
    div()
        .id("loading")
        .absolute()
        .inset_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(gap)
        .bg(theme.background)
        .child(
            Spinner::new("loading-spinner")
                .label(label.clone())
                .size(LOADING_SPINNER),
        )
        .when(labeled, |overlay| {
            overlay.child(
                div()
                    .debug_selector(|| "loading-label".into())
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child(label),
            )
        })
}

fn text_width(
    text: &SharedString,
    size: Pixels,
    weight: gpui::FontWeight,
    window: &Window,
    theme: &Theme,
) -> Pixels {
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..gpui::font(theme.font_family.clone())
        },
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.clone(), size, &[run], None)
        .width
}

fn minimal_rendering(
    title: SharedString,
    glance: &Glance,
    area: Size<Pixels>,
    window: &Window,
    theme: &Theme,
    resume: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let typography = theme.typography;
    let label: SharedString = "Show game".into();
    let button_gap = theme.space(3.0);
    let lines = typography.body_line + typography.secondary_line;
    let shows_status = lines <= area.height;
    let button_height = button_gap + theme.layout.control_xs;
    let shows_button = lines + button_height <= area.height
        && text_width(
            &label,
            typography.secondary,
            gpui::FontWeight::MEDIUM,
            window,
            theme,
        ) + theme.space(4.0)
            <= area.width;
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .bg(theme.background)
        .child(
            div()
                .w_full()
                .px(theme.space(2.0))
                .text_center()
                .truncate()
                .text_title(typography)
                .text_color(theme.foreground)
                .child(title),
        )
        .when(shows_status, |panel| {
            panel.child(
                h_flex()
                    .w_full()
                    .px(theme.space(2.0))
                    .justify_center()
                    .child(client::tab_state(theme, glance, false)),
            )
        })
        .when_some(
            glance.activity.as_ref().filter(|_| {
                let reserved = if shows_button {
                    button_height
                } else {
                    Pixels::ZERO
                };
                lines + reserved + typography.secondary_line <= area.height
            }),
            |panel, activity| {
                panel.child(
                    div()
                        .w_full()
                        .px(theme.space(2.0))
                        .text_center()
                        .truncate()
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                        .child(activity.clone()),
                )
            },
        )
        .when(shows_button, |panel| {
            panel.child(
                div()
                    .debug_selector(|| "show-game".into())
                    .mt(button_gap)
                    .child(
                        Button::new("resume-rendering", label)
                            .variant(Variant::Secondary)
                            .size(button::Size::XSmall)
                            .on_click(resume),
                    ),
            )
        })
}

fn player_cover(
    inactive_tile: bool,
    panel: Option<gpui::Div>,
    click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    #[expect(
        clippy::disallowed_methods,
        reason = "the dim falls on the game, which no theme colors"
    )]
    let dim = gpui::black().opacity(0.4);
    div()
        .id("player-cover")
        .absolute()
        .inset_0()
        .map(|cover| match panel {
            Some(panel) => cover.occlude().child(panel),
            None => cover.block_mouse_except_scroll(),
        })
        .on_click(click.clone())
        .when(inactive_tile, |cover| {
            cover
                .on_aux_click(click)
                .child(div().absolute().inset_0().bg(dim))
        })
}

impl Render for RuffleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let bounds = self.player_bounds;
        self.sync_minimal_state();
        let unavailable = matches!(self.display, Display::Unavailable(_));
        let late = matches!(self.display, Display::Waiting { late: true, .. });
        let cover_minimal = self.covering_minimal && !unavailable;
        let inactive_tile = self.tiled && !self.selected;
        let player = div()
            .id("game")
            .role(Role::Application)
            .aria_label("Game")
            .relative()
            .flex_1()
            .w_full()
            .when_some(self.status.as_ref().err().cloned(), |view, error| {
                let theme = cx.theme();
                view.bg(theme.background)
                    .text_color(theme.foreground)
                    .child(format!("Couldn't start AQW: {error}"))
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &text_field::Copy, _, _| this.edit(Edit::Copy)))
            .on_action(cx.listener(|this, _: &text_field::Cut, _, _| this.edit(Edit::Cut)))
            .on_action(cx.listener(|this, _: &text_field::Paste, _, _| this.edit(Edit::Paste)))
            .on_action(
                cx.listener(|this, _: &text_field::SelectAll, _, _| this.edit(Edit::SelectAll)),
            )
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .child(
                canvas(
                    move |_, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, window, cx| paint(this, hitbox, window, cx),
                )
                .size_full(),
            )
            .when(
                (!matches!(self.loading, Loading::Done) || late) && self.status.is_ok(),
                |view| view.child(loading(self.loading, self.game_size, window, cx.theme())),
            )
            .when(unavailable, |view| {
                view.child(
                    v_flex()
                        .debug_selector(|| "retry-display".into())
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .bg(cx.theme().background)
                        .child(
                            Button::new("retry-frame", "Retry display").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.hide();
                                    cx.notify();
                                },
                            )),
                        ),
                )
            })
            .when_some(
                self.stats
                    .filter(|_| !cover_minimal && !unavailable && !late),
                |view, stats| {
                    view.child(stats::overlay(
                        stats,
                        &self.stats_placement,
                        self.player_bounds,
                        cx.entity(),
                        cx.theme(),
                    ))
                },
            )
            .when(cover_minimal || inactive_tile, |view| {
                let panel =
                    (cover_minimal && matches!(self.loading, Loading::Done) && self.status.is_ok())
                        .then(|| {
                            minimal_rendering(
                                self.title(),
                                &self.glance(Instant::now(), cx),
                                self.game_size,
                                window,
                                cx.theme(),
                                cx.listener(|this, _, window, cx| {
                                    native::present_next_frame_with_players(window);
                                    let mut rendering = this.automation.game_settings().rendering;
                                    rendering.resume();
                                    this.change_game_settings(
                                        |settings| settings.rendering.set(rendering.mode()),
                                        cx,
                                    )
                                }),
                            )
                        });
                let this = cx.weak_entity();
                view.child(player_cover(inactive_tile, panel, move |event, _, cx| {
                    this.update(cx, |this, cx| {
                        // A live resize can move the cover ahead of its mounted player.
                        if !this.tiled || this.native.needs_apply(Some(this.player_bounds), None) {
                            return;
                        }
                        if event.standard_click() && event.click_count() == 2 {
                            cx.emit(TabRequest::ShowSingle);
                        } else if !this.selected {
                            if !this.covering_minimal {
                                this.mouse.select_tile();
                            }
                            cx.emit(TabRequest::Select);
                        }
                    })
                    .ok();
                }))
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .when(!self.tiled, |root| root.child(self.bar(cx)))
            .child(player)
            .when_some(
                self.script.inputs().filter(|_| self.selected),
                |root, inputs| root.child(inputs),
            )
            .when_some(
                self.script.dialogs().filter(|_| self.selected),
                |root, dialogs| root.child(dialogs),
            )
    }
}

impl Focusable for RuffleView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{MouseButton, PlatformInput, point, size};

    #[derive(Default)]
    struct Grid {
        active: usize,
        resumed: bool,
        presses: usize,
        releases: usize,
    }

    impl Render for Grid {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            mira_ui::h_flex().size_full().children((0..2).map(|i| {
                let minimal = i == 1 && !self.resumed;
                let inactive = i != self.active;
                let mut game = div()
                    .size_full()
                    .on_any_mouse_down(cx.listener(|grid, _, _, _| grid.presses += 1))
                    .child(loading(
                        Loading::Percent(36),
                        size(px(420.0), px(240.0)),
                        window,
                        cx.theme(),
                    ));
                game.interactivity()
                    .on_any_mouse_up(cx.listener(|grid, _, _, _| grid.releases += 1));
                div()
                    .id(("tile", i))
                    .relative()
                    .flex_1()
                    .h_full()
                    .child(game)
                    .when(minimal || inactive, |tile| {
                        let panel = minimal.then(|| {
                            minimal_rendering(
                                "Artix".into(),
                                &Glance::quiet("Online"),
                                size(px(420.0), px(240.0)),
                                window,
                                cx.theme(),
                                cx.listener(|grid, _, _, cx| {
                                    grid.resumed = true;
                                    cx.notify();
                                }),
                            )
                        });
                        let grid = cx.entity();
                        tile.child(player_cover(inactive, panel, move |_, _, cx| {
                            grid.update(cx, |grid, cx| {
                                grid.active = i;
                                cx.notify();
                            });
                        }))
                    })
            }))
        }
    }

    struct MinimalTiles;

    impl Render for MinimalTiles {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let running = Glance {
                status: account_card::Status::Running,
                activity: Some("18/50 Bone Dust".into()),
                ..Glance::quiet("Running")
            };
            let waiting = Glance {
                status: account_card::Status::NeedsYou,
                ..Glance::quiet("Needs input")
            };
            let tiles = [
                (376.0, 275.0),
                (188.0, 137.0),
                (125.0, 91.0),
                (94.0, 69.0),
                (80.0, 53.0),
                (60.0, 40.0),
                (48.0, 32.0),
            ];
            div()
                .size_full()
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .bg(theme.border)
                .children(tiles.into_iter().flat_map(|(width, height)| {
                    let area = size(px(width), px(height));
                    [("Artix", &running), ("Legion Revenant Farmer 02", &waiting)]
                        .map(|(title, glance)| {
                            minimal_rendering(
                                title.into(),
                                glance,
                                area,
                                window,
                                &theme,
                                |_, _, _| {},
                            )
                        })
                        .map(|panel| {
                            div()
                                .relative()
                                .w(px(width))
                                .h(px(height))
                                .child(player_cover(false, Some(panel), |_, _, _| {}))
                        })
                }))
        }
    }

    #[test]
    fn snapshot_minimal_tiles() {
        mira_ui::snapshot("minimal-tiles", size(px(840.0), px(500.0)), |_, cx| {
            cx.new(|_| MinimalTiles)
        });
    }

    #[test]
    fn grid_clicks_focus_games_in_full_and_minimal_rendering() {
        mira_ui::snapshot_with(
            "grid-resume-rendering",
            size(px(840.0), px(240.0)),
            |_, cx| cx.new(|_| Grid::default()),
            |cx, owner| {
                let mut click = |x, y, button| {
                    let position = point(px(x), px(y));
                    for event in [
                        PlatformInput::MouseDown(MouseDownEvent {
                            button,
                            position,
                            click_count: 1,
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            button,
                            position,
                            click_count: 1,
                            ..Default::default()
                        }),
                    ] {
                        cx.update_window(owner, |_, window, cx| window.dispatch_event(event, cx))
                            .unwrap();
                        cx.run_until_parked();
                    }
                    cx.update_window(owner, |_, window, cx| {
                        let grid = window.root::<Grid>().unwrap().unwrap();
                        let grid = grid.read(cx);
                        (grid.active, grid.resumed, grid.presses, grid.releases)
                    })
                    .unwrap()
                };
                assert_eq!(click(460.0, 24.0, MouseButton::Left), (1, false, 0, 0));
                assert_eq!(click(40.0, 24.0, MouseButton::Right), (0, false, 0, 0));
                assert_eq!(click(40.0, 24.0, MouseButton::Left), (0, false, 1, 1));
                assert_eq!(click(630.0, 144.0, MouseButton::Left), (0, true, 1, 1));
                assert_eq!(click(460.0, 24.0, MouseButton::Left), (1, true, 1, 1));
                assert_eq!(click(460.0, 24.0, MouseButton::Left), (1, true, 2, 2));
            },
        );
    }

    #[gpui::test]
    fn show_game_appears_only_where_it_fits(cx: &mut gpui::TestAppContext) {
        struct Tile(Size<Pixels>);
        impl Render for Tile {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .relative()
                    .w(self.0.width)
                    .h(self.0.height)
                    .child(minimal_rendering(
                        "Artix".into(),
                        &Glance::quiet("Online"),
                        self.0,
                        window,
                        cx.theme(),
                        |_, _, _| {},
                    ))
            }
        }
        cx.update(mira_ui::init);
        let (tile, cx) = cx.add_window_view(|_, _| Tile(Size::default()));
        let mut button_in = |area: Size<Pixels>| {
            tile.update(cx, |tile, cx| {
                tile.0 = area;
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds("show-game")
        };
        let whole = button_in(size(px(420.0), px(240.0))).expect("room for the button");
        assert_eq!(button_in(size(px(80.0), px(53.0))), None);
        for side in (8..=160).step_by(2).map(|side| px(side as f32)) {
            for area in [size(side, px(240.0)), size(px(420.0), side)] {
                if let Some(button) = button_in(area) {
                    assert_eq!(button.size, whole.size, "squeezed in {area:?}");
                    assert!(
                        button.origin.x >= px(0.0)
                            && button.origin.y >= px(0.0)
                            && button.right() <= area.width
                            && button.bottom() <= area.height,
                        "{button:?} spills out of {area:?}"
                    );
                }
            }
        }
    }

    #[gpui::test]
    fn the_loading_label_shows_only_where_it_fits(cx: &mut gpui::TestAppContext) {
        struct Tile(Size<Pixels>);
        impl Render for Tile {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .relative()
                    .w(self.0.width)
                    .h(self.0.height)
                    .child(loading(Loading::Percent(100), self.0, window, cx.theme()))
            }
        }
        cx.update(mira_ui::init);
        let (tile, cx) = cx.add_window_view(|_, _| Tile(Size::default()));
        let mut label_in = |area: Size<Pixels>| {
            tile.update(cx, |tile, cx| {
                tile.0 = area;
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds("loading-label")
        };
        let whole = label_in(size(px(420.0), px(240.0))).expect("room for the label");
        assert_eq!(label_in(size(px(68.0), px(48.0))), None);
        for side in (8..=160).step_by(4).map(|side| px(side as f32)) {
            for area in [size(side, px(240.0)), size(px(420.0), side)] {
                if let Some(label) = label_in(area) {
                    assert_eq!(label.size, whole.size, "squeezed in {area:?}");
                    assert!(
                        label.origin.x >= px(0.0)
                            && label.origin.y >= px(0.0)
                            && label.right() <= area.width
                            && label.bottom() <= area.height,
                        "{label:?} spills out of {area:?}"
                    );
                }
            }
        }
    }
}
