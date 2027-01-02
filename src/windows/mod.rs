mod account;
pub(crate) mod app_menu;
mod client;
mod clock;
mod core_bots;
mod desktop;
mod display;
mod dotnet;
mod environment;
mod file_panel;
mod form;
mod game_bar;
mod glance;
mod input;
mod inputs_dialog;
mod inputs_form;
mod launch_notice;
mod loader_grabber;
mod log_page;
mod manager;
mod menu;
mod notices;
mod package_dialogs;
mod packet_lines;
mod packet_log;
mod packets;
mod profile_form;
mod profiles;
pub(crate) mod quit;
mod redacted;
mod replace_dialog;
mod script;
mod script_dialog;
mod script_form;
mod scripts;
pub(crate) mod settings;
pub(crate) mod shortcuts;
mod shown_tab;
mod single_window;
pub(crate) mod startup;
mod stats;
mod switch;
mod text_input;
mod tools;
mod updates;
mod window_drag;

#[path = "macos.rs"]
mod native;

use std::{
    ops::Range,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use crate::{
    accounts::{
        AccountId, AccountsStore,
        account_settings::{self, ClientMode, GameOptions},
        combat_profiles::{self, CombatProfileStore},
    },
    automation::{
        auto_attack, auto_relogin, game_settings, scripts::Settings as ScriptOptions,
        settings::Automation, sign_in::ConnectionStatus,
    },
    domain::roster::Seat,
    lite,
    ruffle::{
        self, Msg, Output, PlayerLaunch,
        context_menu::{ContextMenu, MenuSelection},
        extras::ExtrasStore,
        shared_objects,
        view::{Edit, ViewEvent},
    },
    session,
    tabs::{
        Runtime,
        jobs::RunEvent,
        presence::PresenceChanged,
        registry::{TabPlayer as _, TabRegistry, TabResources, TabWindow as _},
        script::{Script, ScriptHost, TabRequest},
        script_log::ScriptLog,
    },
};
#[cfg(test)]
use futures::FutureExt as _;
use futures::future::Shared;
use glance::Glance;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, CursorStyle, DispatchPhase, Entity,
    FocusHandle, Focusable, Hitbox, HitboxBehavior, InteractiveElement as _, IntoElement,
    KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Render, Role, ScrollEvent, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Align, Button, DropdownMenu, MenuItem, Spinner,
        button::{self, Variant},
        text_field,
    },
    text_width, v_flex,
};
use native::NativeView;
use ruffle_core::backend::ui::MouseCursor;

#[cfg(test)]
pub(crate) use client::driver;
use client::{
    Client, CloseSession, MoveToNewWindow, ToggleGrid, ToggleSidebar, bar_title, drag_area,
    window_bar,
};
pub(crate) use client::{
    OpenClient, bind_keys, open_initial_window, open_launch_window, register as register_client,
    show as show_client,
};
use display::Display;
#[cfg(test)]
pub(crate) use game_bar::OpenBank;
pub(crate) use launch_notice::LaunchNotice;
pub(crate) use manager::{OpenManager, open as open_manager};
pub(crate) use profiles::{
    OpenCombatProfiles, bind_keys as bind_profile_keys, open as open_combat_profiles,
};
use scripts::LoadScript;
use shown_tab::{ToolTarget, on_change};
pub(crate) use tools::init as init_tools;
use tools::{OpenTool, Tool};

const UNFOCUSED_FRAME: std::time::Duration =
    std::time::Duration::from_millis(1000 / game_settings::BACKGROUND_FPS as u64);

/// A separately invalidated part of a view that shares its owner's state and actions.
struct Region<T: 'static> {
    #[cfg(test)]
    renders: usize,
    owner: gpui::WeakEntity<T>,
    draw: fn(&mut T, &mut Window, &mut Context<T>) -> gpui::AnyElement,
}

impl<T: 'static> Region<T> {
    fn new(
        cx: &mut Context<T>,
        draw: fn(&mut T, &mut Window, &mut Context<T>) -> gpui::AnyElement,
    ) -> Entity<Self> {
        let owner = cx.weak_entity();
        cx.new(|_| Self {
            owner,
            draw,
            #[cfg(test)]
            renders: 0,
        })
    }
}

impl<T: 'static> Render for Region<T> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        self.owner
            .update(cx, |owner, cx| (self.draw)(owner, window, cx))
            .unwrap_or_else(|_| gpui::Empty.into_any_element())
    }
}

impl gpui::EventEmitter<TabRequest> for PlayerView {}

// A reply can already be buffered when its player fails. Treat it as a
// closed channel even if the exit notification hasn't reached GPUI yet.
struct PlayerReply<T> {
    receiver: async_channel::Receiver<T>,
    exit: session::PlayerExit,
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

pub struct PlayerView {
    game: Entity<Region<Self>>,
    toolbar: Entity<Region<Self>>,
    session: Runtime,
    worker: Shared<gpui::Task<()>>,
    switch: Option<switch::Switch>,
    span: tracing::Span,
    loading: Loading,
    tiled: bool,
    selected: bool,
    stats: Option<crate::ruffle::stats::Report>,
    stats_placement: stats::Placement,
    player_bounds: Bounds<Pixels>,
    game_size: Size<Pixels>,
    dialog_area: Option<script::DialogArea>,
    display: Display,
    covering_minimal: bool,
    native: Option<NativeView>,
    focus: FocusHandle,
    hovered: bool,
    mouse: input::Mouse,
    cursor: MouseCursor,
    text_field_focused: bool,
    marked: Option<Range<usize>>,
    modifiers: gpui::Modifiers,
    automation: Automation,
    packets: Entity<packet_log::PacketLog>,
    settings_account: Option<AccountId>,
    script_options: ScriptOptions,
    extras: Rc<ExtrasStore>,
    login_captured: bool,
    servers: Entity<Vec<String>>,
    bar: game_bar::BarState,
    bar_layout: client::BarLayout,
    script: Script,
    dialog_queue: Entity<crate::tabs::dialogs::DialogQueue>,
    script_ui: script::ScriptUi,
    script_log: Entity<ScriptLog>,
    account: Option<account::Link>,
    status: Result<Option<crate::automation::sign_in::ConnectionStatus>, String>,
    seat: Seat,
    full_screen: bool,
    control_revision: u64,
    window: AnyWindowHandle,
    _window_events: Option<[Subscription; 4]>,
    _profiles: Subscription,
    _quit: Subscription,
    _redact: Subscription,
    outputs: Option<gpui::Task<()>>,
}

type Exited = tokio::sync::oneshot::Receiver<anyhow::Result<session::Shutdown>>;
type Stats = tokio::sync::watch::Receiver<Option<ruffle::stats::Report>>;

#[cfg(test)]
struct TestMount(fn(ClientMode, &Window, &mut App) -> anyhow::Result<Mounted>);

#[cfg(test)]
impl gpui::Global for TestMount {}

struct Mounted {
    session: Runtime,
    native: Option<NativeView>,
    worker: Shared<gpui::Task<()>>,
    span: tracing::Span,
    captured: crate::automation::packets::PacketInbox,
    exited: Exited,
    outputs: Outputs,
}

enum Outputs {
    Standard(async_channel::Receiver<Output>, Stats),
    Lite(async_channel::Receiver<session::Output>),
}

impl PlayerView {
    fn mount(
        mode: ClientMode,
        account: Option<AccountId>,
        resources: &TabResources,
        automation: &Automation,
        seat: &Seat,
        window: &Window,
        cx: &mut App,
    ) -> anyhow::Result<Mounted> {
        #[cfg(test)]
        if let Some(mount) = cx.try_global::<TestMount>() {
            return (mount.0)(mode, window, cx);
        }
        static SESSIONS: AtomicU64 = AtomicU64::new(1);
        // At error level the span stays enabled under any filter, so every event names its session.
        let span = tracing::error_span!(
            "session",
            id = SESSIONS.fetch_add(1, Ordering::Relaxed),
            mode = ?mode
        );
        let (captured_tx, captured) = crate::automation::packets::pending();
        let (exit, exited) = tokio::sync::oneshot::channel();
        let launch = session::Launch {
            captured: captured_tx,
            automation: automation.clone(),
            profiles: combat_profiles::watch(cx),
            armies: resources.armies.clone(),
            roster: seat.viewer(),
            span: span.clone(),
        };
        let (session, worker, native, storage, outputs) = match mode {
            ClientMode::Lite => {
                let (send, outputs) = async_channel::unbounded();
                let (session, worker) =
                    lite::Runtime::spawn(resources.lite.clone(), launch, send, exit)?;
                (
                    Runtime::Lite(session),
                    worker,
                    None,
                    None,
                    Outputs::Lite(outputs),
                )
            }
            ClientMode::Standard => {
                let character = account
                    .filter(|_| crate::settings::separate_aqw_settings(cx))
                    .map(|id| account_settings::folder(&id, cx))
                    .transpose()?;
                let storage =
                    TabRegistry::storage(shared_objects::seed(&resources.data), character, cx);
                let mut native = NativeView::attach(window)?;
                let (outputs_tx, outputs) = async_channel::unbounded();
                let (stats_tx, stats) = tokio::sync::watch::channel(None);
                let folder = storage.folder.clone();
                let launch = PlayerLaunch {
                    network: resources.network.clone(),
                    session: launch,
                    preferences: crate::settings::player(cx),
                    storage,
                    outputs: outputs_tx,
                    stats: stats_tx,
                    extras: resources.extras.watch(),
                };
                let (player, worker) = ruffle::Runtime::spawn(launch, exit)?;
                let inbox = player.inbox();
                let watched = player.inbox();
                let occlusion = automation.clone();
                native.connect(
                    move |shown_at| inbox.request_frame(shown_at),
                    move |visible| {
                        occlusion.set_occluded(!visible);
                        watched.post(Msg::View(ViewEvent::Visible(visible)));
                    },
                );
                let session = Runtime::from(player);
                let storage = session.until_stop().map(|running| (folder, running));
                (
                    session,
                    worker,
                    Some(native),
                    storage,
                    Outputs::Standard(outputs, stats),
                )
            }
        };
        let worker = TabRegistry::track(worker, (), storage, cx);
        Ok(Mounted {
            session,
            native,
            worker,
            span,
            captured,
            exited,
            outputs,
        })
    }

    fn new(
        mode: ClientMode,
        account: Option<AccountId>,
        resources: &TabResources,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<Entity<PlayerView>> {
        #[cfg(test)]
        if mode == ClientMode::Standard && cx.default_global::<TabRegistry>().detached {
            return Ok(cx.new(|cx| Self::detached(window, cx)));
        }
        let automation = Automation::default();
        let seat = resources.roster.seat();
        let Mounted {
            session,
            native,
            worker,
            span,
            captured,
            exited,
            outputs,
        } = Self::mount(mode, account, resources, &automation, &seat, window, cx)?;
        Ok(cx.new(|cx| {
            Self::watch_script_options(&automation, cx);
            let packets =
                cx.new(|cx| packet_log::PacketLog::new(captured, session.exit().clone(), cx));
            let exit = session.exit().clone();
            let outputs = Self::watch_outputs(outputs, exit, exited, &automation, cx);
            let full_screen = window.is_fullscreen();
            if let Some(player) = session.standard() {
                player.set_full_screen(full_screen);
            }
            let focus = cx.focus_handle();
            let observers = session
                .standard()
                .map(|_| Self::watch_window(&focus, window, cx));
            let profiles = cx.observe_global::<CombatProfileStore>(Self::follow_moved_profile);
            Self {
                game: Region::new(cx, Self::game),
                toolbar: Region::new(cx, game_bar::bar),
                session,
                worker,
                switch: None,
                span,
                loading: Loading::Started,
                tiled: false,
                selected: false,
                stats: None,
                stats_placement: stats::Placement::default(),
                player_bounds: Bounds::default(),
                game_size: Size::default(),
                dialog_area: None,
                display: Display::default(),
                covering_minimal: false,
                native,
                focus,
                hovered: false,
                mouse: input::Mouse::default(),
                cursor: MouseCursor::Arrow,
                text_field_focused: false,
                marked: None,
                modifiers: Default::default(),
                automation,
                packets,
                settings_account: None,
                script_options: ScriptOptions::default(),
                extras: resources.extras.clone(),
                login_captured: false,
                servers: cx.new(|_| Vec::new()),
                bar: game_bar::BarState::new(window, cx),
                bar_layout: client::BarLayout::default(),
                script: Script::default(),
                dialog_queue: cx.new(|_| Default::default()),
                script_ui: script::ScriptUi::default(),
                script_log: cx.new(ScriptLog::new),
                account: None,
                status: Ok(None),
                seat,
                full_screen,
                control_revision: 0,
                window: window.window_handle(),
                _window_events: observers,
                _profiles: profiles,
                _quit: Self::stop_on_quit(cx),
                _redact: Self::follow_redact(cx),
                outputs: Some(outputs),
            }
        }))
    }

    fn watch_window(
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 4] {
        [
            cx.on_focus(focus, window, |this: &mut Self, window, _| {
                let Some(player) = this.session.standard() else {
                    return;
                };
                player.send(ViewEvent::Focus(window.is_window_active()));
                let held = if window.is_window_active() {
                    menu::modifiers()
                } else {
                    Default::default()
                };
                for event in input::modifier_keys(this.modifiers, held) {
                    player.send(event);
                }
                this.modifiers = held;
            }),
            cx.on_blur(focus, window, |this: &mut Self, _, _| this.lose_focus()),
            cx.observe_window_bounds(window, |this: &mut Self, window, _| {
                this.match_full_screen(window)
            }),
            cx.observe_window_activation(window, |this: &mut Self, window, _| {
                this.send_view_event(ViewEvent::Focus(
                    window.is_window_active() && this.focus.is_focused(window),
                ));
                this.throttle(window);
                if !window.is_window_active() {
                    this.modifiers = Default::default();
                }
            }),
        ]
    }

    fn lose_focus(&mut self) {
        if let Some(player) = self.session.standard() {
            player.send(ViewEvent::Focus(false));
            player.release_keys();
        }
        self.modifiers = Default::default();
    }

    fn match_full_screen(&mut self, window: &Window) {
        let full = window.is_fullscreen();
        if self.full_screen != full {
            self.full_screen = full;
            if let Some(player) = self.session.standard() {
                player.set_full_screen(full);
            }
        }
    }

    fn move_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hide();
        self.lose_focus();
        self.mouse = input::Mouse::default();
        if let Some(native) = &mut self.native
            && let Err(error) = native.move_to(window)
        {
            tracing::error!(%error, "couldn't draw the player in its new window");
        }
        self.window = window.window_handle();
        self._window_events = self
            .native
            .as_ref()
            .map(|_| Self::watch_window(&self.focus, window, cx));
        self.bar.move_to(window, cx);
        self.match_full_screen(window);
    }

    fn watch_outputs(
        outputs: Outputs,
        exit: session::PlayerExit,
        exited: Exited,
        automation: &Automation,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        match outputs {
            Outputs::Standard(outputs, stats) => Self::watch_player(
                exit,
                exited,
                outputs,
                stats,
                automation,
                Self::present_menu,
                cx,
            ),
            Outputs::Lite(outputs) => cx.spawn(async move |this, cx| {
                Self::listen(
                    &this,
                    cx,
                    exit,
                    exited,
                    outputs,
                    Self::handle_session_output,
                )
                .await;
            }),
        }
    }

    fn watch_player(
        exit: session::PlayerExit,
        exited: Exited,
        outputs: async_channel::Receiver<Output>,
        mut stats: Stats,
        automation: &Automation,
        present_menu: fn(&Self, ContextMenu, &mut Context<Self>) -> gpui::Task<()>,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        let minimal = on_change(
            automation.watch_game_settings(),
            cx,
            |this: &mut Self, cx| {
                let minimal = this.automation.minimal_rendering();
                let covered = this.covering_minimal && this.display.is_hidden();
                if minimal != covered && (minimal || this.selected || this.tiled) {
                    this.sync_minimal_state();
                    App::notify(cx, this.game.entity_id());
                }
            },
        );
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
                        App::notify(cx, this.game.entity_id());
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let mut menu_task = None;
            Self::listen(
                &this,
                cx,
                exit,
                exited,
                outputs,
                |this, output, cx| match output {
                    Output::Menu(menu) => this.update(cx, |this: &mut Self, cx| {
                        menu_task = Some(present_menu(this, menu, cx));
                    }),
                    Output::Session(output) => Self::handle_session_output(this, output, cx),
                    Output::Link(url) => {
                        this.update(cx, |_: &mut Self, cx| cx.open_url(url.as_str()))
                    }
                    Output::FrameClock(enabled) => this.update(cx, |this: &mut Self, _| {
                        if let Some(native) = &this.native {
                            native.set_frame_clock(enabled);
                        }
                    }),
                    Output::Cursor(cursor) => this.update(cx, |this: &mut Self, cx| {
                        if this.cursor != cursor {
                            this.cursor = cursor;
                            App::notify(cx, this.game.entity_id());
                        }
                    }),
                    Output::TextFieldFocused(focused) => this.update(cx, |this, cx| {
                        this.text_field_focused = focused;
                        App::notify(cx, this.game.entity_id());
                    }),
                    Output::FullScreen(full) => {
                        let window = this.read_with(cx, |this, _| this.window)?;
                        window.update(cx, |_, window, _| {
                            if window.is_fullscreen() != full {
                                window.toggle_fullscreen();
                            }
                        })
                    }
                },
            )
            .await;
            drop((stats, minimal));
        })
    }

    async fn listen<T>(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        exit: session::PlayerExit,
        mut exited: Exited,
        outputs: async_channel::Receiver<T>,
        mut handle: impl FnMut(&gpui::WeakEntity<Self>, T, &mut gpui::AsyncApp) -> anyhow::Result<()>,
    ) {
        let listen = async {
            while let Ok(output) = outputs.recv().await {
                if exit.stopped() || handle(this, output, cx).is_err() {
                    break;
                }
            }
        };
        let result = tokio::select! {
            biased;
            exit = &mut exited => exit,
            () = listen => exited.await,
        };
        let error = match result {
            Ok(Ok(_)) => return,
            Ok(Err(error)) => error.to_string(),
            Err(_) => session::UNEXPECTED_EXIT.into(),
        };
        let _ = this.update(cx, |this, cx| this.player_failed(error, cx));
    }

    fn handle_session_output(
        this: &gpui::WeakEntity<Self>,
        output: session::Output,
        cx: &mut gpui::AsyncApp,
    ) -> anyhow::Result<()> {
        match output {
            session::Output::Beep => {
                objc2_app_kit::NSBeep();
                Ok(())
            }
            session::Output::AutoRelogin(report) => {
                this.update(cx, |this: &mut Self, cx| match report {
                    auto_relogin::Report::Servers(servers) => {
                        if this.servers.read(cx) != &servers {
                            this.servers.write(cx, servers);
                        }
                    }
                    auto_relogin::Report::LoginCaptured => {
                        if !std::mem::replace(&mut this.login_captured, true) {
                            App::notify(cx, this.toolbar.entity_id());
                        }
                    }
                })
            }
            session::Output::Loading(_) | session::Output::Loaded => {
                this.update(cx, |this: &mut Self, cx| {
                    this.loading = match output {
                        session::Output::Loading(percent) => Loading::Percent(percent),
                        _ => Loading::Done,
                    };
                    this.changed(cx);
                })
            }
            session::Output::Location(arrival) => this.update(cx, |this: &mut Self, cx| {
                let identity = this.bar.located(arrival);
                cx.emit(PresenceChanged);
                if this.identified(identity, cx) {
                    this.changed(cx);
                } else {
                    this.publish_status(cx);
                }
            }),
            session::Output::Connection(status) => this.update(cx, |this: &mut Self, cx| {
                if let ConnectionStatus::Failed(error)
                | ConnectionStatus::Disconnected(auto_relogin::Relogin::GaveUp(error)) = &status
                {
                    tracing::warn!(%error, "login failed");
                }
                this.signed_in(status, cx)
            }),
            session::Output::Watchdog(fired) => {
                this.update(cx, |this: &mut Self, cx| this.watchdog_fired(fired, cx))
            }
        }
    }

    fn present_menu(&self, menu: ContextMenu, cx: &mut Context<Self>) -> gpui::Task<()> {
        let Some(native) = &self.native else {
            return gpui::Task::ready(());
        };
        let view = native.input_view();
        let exit = self.session.exit().clone();
        let (smooth_motion, stats) = (menu.smooth_motion, menu.stats);
        let selection = menu::show(view.clone(), self.player_bounds, menu, self.extras.get());
        cx.spawn(async move |this, cx| {
            let selection = selection.await;
            if exit.stopped() {
                return;
            }
            menu::sync_modifiers(&view);
            let Ok(window) = this.read_with(cx, |this, _| this.window) else {
                return;
            };
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this: &mut Self, cx| {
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
                    if let Some(player) = this.session.standard() {
                        player.close_menu(selection);
                    }
                    this.restore_modifiers(window);
                });
            });
        })
    }

    pub(crate) fn player_running(&self) -> bool {
        !self.session.exit().stopped()
    }

    fn player_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if self.status.is_err() {
            return;
        }
        self.session.exit().fail(error);
        let Some(error) = self.session.exit().failure().map(str::to_owned) else {
            return;
        };
        if self.retreating() {
            self.finish_departure(cx);
            return;
        }
        if let Some(entry) = self.disable_script(cx) {
            self.log_run(&entry, RunEvent::PlayerFailed(error.clone()), cx);
        }
        tracing::error!(%error, "the player failed");
        self.status = Err(StartError::MountFailed.body().into());
        self.bar.located(None);
        self.bar.identified(None);
        self.login_captured = false;
        self.reset_automation();
        self.automation.set_capture(false);
        self.packets.update(cx, |log, _| log.stop_capture());
        if let Some(native) = &self.native {
            native.set_frame_clock(false);
        }
        self.display = Display::default();
        self.stats = None;
        self.cursor = MouseCursor::Arrow;
        self.text_field_focused = false;
        cx.emit(TabRequest::CancelLogin);
        self.finish_departure(cx);
        self.changed(cx);
    }

    fn command(&self, command: session::Command) {
        if self.player_running() {
            self.session.command(command);
        }
    }

    fn request<T>(
        &self,
        build: impl FnOnce(async_channel::Sender<T>) -> session::Command,
    ) -> PlayerReply<T> {
        let (reply, receiver) = async_channel::bounded(1);
        self.command(build(reply));
        PlayerReply {
            receiver,
            exit: self.session.exit().clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn detached(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<crate::settings::PreferencesStore>() {
            let path = std::env::temp_dir().join("mira-detached-player-settings.json");
            crate::settings::preview(path, Default::default(), cx);
        }
        let (_, captured) = crate::automation::packets::pending();
        let session = Runtime::from(ruffle::Runtime::detached());
        let packets = cx.new(|cx| packet_log::PacketLog::new(captured, session.exit().clone(), cx));
        Self {
            game: Region::new(cx, Self::game),
            toolbar: Region::new(cx, game_bar::bar),
            session,
            worker: gpui::Task::ready(()).shared(),
            switch: None,
            span: tracing::Span::none(),
            loading: Loading::Done,
            tiled: false,
            selected: false,
            stats: None,
            stats_placement: stats::Placement::default(),
            player_bounds: Bounds::default(),
            game_size: Size::default(),
            dialog_area: None,
            display: Display::default(),
            covering_minimal: false,
            native: Some(NativeView::detached()),
            focus: cx.focus_handle(),
            hovered: false,
            mouse: input::Mouse::default(),
            cursor: MouseCursor::Arrow,
            text_field_focused: false,
            marked: None,
            modifiers: Default::default(),
            automation: Automation::default(),
            packets,
            settings_account: None,
            script_options: ScriptOptions::default(),
            extras: Rc::new(ExtrasStore::new(Default::default())),
            login_captured: false,
            servers: cx.new(|_| Vec::new()),
            bar: game_bar::BarState::new(window, cx),
            bar_layout: client::BarLayout::default(),
            script: Script::default(),
            dialog_queue: cx.new(|_| Default::default()),
            script_ui: script::ScriptUi::default(),
            script_log: cx.new(ScriptLog::new),
            account: None,
            status: Ok(None),
            seat: crate::domain::roster::Roster::default().seat(),
            full_screen: false,
            control_revision: 0,
            window: window.window_handle(),
            _window_events: None,
            _profiles: Subscription::new(|| {}),
            _quit: Self::stop_on_quit(cx),
            _redact: Self::follow_redact(cx),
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
        self.switch = None;
        if self.session.closing() {
            return;
        }
        self.settings_account = None;
        self.stop_player();
    }

    fn stop_player(&mut self) {
        self.outputs = None;
        self._window_events = None;
        self.script = Script::default();
        self.script_ui = script::ScriptUi::default();
        self.session.stop();
        self.seat.publish(None);
        self.display = Display::default();
        self.native = None;
    }

    fn reset_automation(&self) {
        self.automation.set_online(false);
        self.automation.set_script_run(None);
        self.automation
            .update_spammer(|settings| settings.enabled = false);
        self.automation.report_spammer(Default::default());
    }

    fn toolbar(&self, cx: &App) -> impl IntoElement + use<> {
        self.toolbar.clone().cached(
            gpui::StyleRefinement::default()
                .flex_none()
                .w_full()
                .h(cx.theme().layout.chrome),
        )
    }

    fn watch_script_options(automation: &Automation, cx: &mut Context<Self>) {
        on_change(automation.watch_scripts(), cx, |this, cx| {
            let options = this.automation.scripts();
            if let Some(account) = &this.settings_account
                && options != this.script_options
            {
                let before = std::mem::replace(&mut this.script_options, options);
                account_settings::change(account, cx, move |settings| {
                    settings.edit_scripts(before, options)
                });
            }
            this.changed(cx);
        })
        .detach();
    }

    fn use_account_settings(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if self.settings_account.as_ref() == Some(&account) {
            return;
        }
        if self.settings_account.is_some() {
            // A character can change in place. Retire both its preview and
            // any GPU completions still addressed to the previous character.
            self.clear_display();
        }
        let settings = account_settings::get(&account, cx);
        settings.options.apply_to(&self.automation);
        // Loading the last committed options also wakes the script watcher.
        self.script_options = self
            .automation
            .update_scripts(|scripts| *scripts = settings.scripts);
        self.settings_account = Some(account);
        cx.notify();
    }

    fn save_options(
        &self,
        edit: impl FnOnce(&mut GameOptions) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(account) = &self.settings_account {
            account_settings::change(account, cx, |settings| edit(&mut settings.options));
        }
    }

    pub(super) fn change_script_options(&self, edit: impl FnOnce(&mut ScriptOptions)) {
        if self.settings_account.is_some() {
            self.automation.update_scripts(edit);
        }
    }

    fn change_auto_relogin(
        &mut self,
        change: impl FnOnce(&mut auto_relogin::Settings) + Clone + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.automation.update_auto_relogin(change.clone());
        self.save_options(
            |options| {
                change(&mut options.relogin);
                options.relogin = std::mem::take(&mut options.relogin).normalized();
            },
            cx,
        );
    }

    fn send_view_event(&self, event: ViewEvent) {
        if let Some(player) = self.session.standard() {
            player.send(event);
        }
    }

    fn restore_modifiers(&mut self, window: &mut Window) {
        self.modifiers = if window.is_window_active() && self.focus.is_focused(window) {
            menu::modifiers()
        } else {
            Default::default()
        };
        for event in input::modifier_keys(Default::default(), self.modifiers) {
            self.send_view_event(event);
        }
        window.refresh();
    }

    fn change_auto_attack(
        &mut self,
        change: impl FnOnce(&mut auto_attack::Settings),
        cx: &mut Context<Self>,
    ) {
        let previous = self.automation.auto_attack().profile;
        let attack = self.automation.update_auto_attack(change);
        if attack.profile != previous {
            self.save_options(|options| options.auto_attack_profile = attack.profile, cx);
        }
    }

    fn follow_moved_profile(&mut self, cx: &mut Context<Self>) {
        let store = cx.global::<CombatProfileStore>();
        if let Some(name) = self.automation.auto_attack().profile
            && let Some(to) = store.moved_to(&name)
        {
            self.automation
                .update_auto_attack(|settings| settings.profile = to);
        }
    }

    fn change_game_settings(
        &mut self,
        change: impl FnOnce(&mut game_settings::Settings) + Clone + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let minimal = self.automation.minimal_rendering();
        self.automation.update_game_settings(change.clone());
        if self.session.standard().is_some() && minimal != self.automation.minimal_rendering() {
            App::notify(cx, self.game.entity_id());
        }
        self.save_options(
            |options| {
                change(&mut options.game);
                options.game = std::mem::take(&mut options.game).normalized();
            },
            cx,
        );
    }

    fn change_frame_rate(&mut self, fps: u32, cx: &mut Context<Self>) {
        if let Some(fps) = self.automation.set_frame_rate(fps) {
            self.save_options(move |options| options.frame_rate = Some(fps), cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = input::key(&event.keystroke) {
            // AppKit can still run a menu equivalent after GPUI skips a binding.
            if Edit::of(key).is_some()
                || self.text_field_focused && shortcuts::blocks_menu_key(&event.keystroke, cx)
            {
                cx.stop_propagation();
            }
            self.send_view_event(ViewEvent::KeyDown(key));
        }
    }

    fn edit(&mut self, edit: Edit) {
        self.send_view_event(ViewEvent::Edit(edit));
    }

    fn key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(key) = input::key(&event.keystroke) {
            self.send_view_event(ViewEvent::KeyUp(key));
        }
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        for event in input::modifier_keys(self.modifiers, event.modifiers) {
            self.send_view_event(event);
        }
        self.modifiers = event.modifiers;
    }
}

fn paint(this: Entity<PlayerView>, hitbox: Hitbox, window: &mut Window, cx: &mut App) {
    if let Some(picture) = this
        .read(cx)
        .picture()
        .filter(|picture| display::presentable(picture, cx))
    {
        window.paint_surface(hitbox.bounds, picture.image.clone());
    }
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
                match this.mouse.down(event, down_hitbox.bounds) {
                    input::Press::Game(event) => this.send_view_event(event),
                    input::Press::ShowSingle => cx.emit(TabRequest::ShowSingle),
                }
            });
        }
    });
    let up_view = this.clone();
    let up_hitbox = hitbox.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let dragging = cx.has_active_drag();
            up_view.update(cx, |this, _| {
                let over_game = up_hitbox.is_hovered(window) && !dragging && this.pointer_ready();
                if let Some(event) = this.mouse.up(event, up_hitbox.bounds, over_game) {
                    this.send_view_event(event);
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
        let hovered = move_hitbox.is_hovered(window) && !cx.has_active_drag();
        move_view.update(cx, |this, _| {
            let captured = this.mouse.dragging(event.pressed_button);
            let hovered = hovered && this.pointer_ready();
            if hovered || captured {
                this.send_view_event(ViewEvent::MouseMove(input::stage_point(
                    event.position,
                    move_hitbox.bounds,
                )));
            } else if this.hovered {
                this.send_view_event(ViewEvent::MouseLeave);
            }
            this.hovered = hovered || captured;
        });
    });
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
            this.update(cx, |this, _| {
                if this.pointer_ready() {
                    this.send_view_event(ViewEvent::Wheel(input::wheel(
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
const SWITCHING_SPINNER: Pixels = px(14.0);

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
        Loading::Started | Loading::Done => "Loading…".into(),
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

struct PanelAction {
    label: &'static str,
    control: gpui::AnyElement,
    extra_width: Pixels,
}

impl PanelAction {
    fn trigger(label: &'static str) -> Button {
        Button::new("panel-trigger", label)
            .variant(Variant::Secondary)
            .size(button::Size::XSmall)
    }

    fn button(
        label: &'static str,
        click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label,
            control: Self::trigger(label).on_click(click).into_any_element(),
            extra_width: Pixels::ZERO,
        }
    }

    fn servers(view: gpui::WeakEntity<PlayerView>, theme: &Theme) -> Self {
        let label = "Choose server";
        let menu = DropdownMenu::new("panel-servers")
            .trigger(Self::trigger(label).shows_value())
            .align(Align::Center)
            .items(move |_, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                view.read(cx)
                    .servers
                    .read(cx)
                    .iter()
                    .map(|server| {
                        let view = view.downgrade();
                        let server = server.clone();
                        MenuItem::action(server.clone(), move |_, cx| {
                            let _ = view.read_with(cx, |view, cx| view.choose_server(&server, cx));
                        })
                    })
                    .collect()
            });
        Self {
            label,
            control: menu.into_any_element(),
            extra_width: button::Size::XSmall.icon_size() + theme.space(1.0),
        }
    }
}

impl PlayerView {
    fn choose_server(&self, server: &str, cx: &App) {
        if !self.switching()
            && self.session.mode() == ClientMode::Lite
            && matches!(
                self.login_status(),
                Ok(Some(ConnectionStatus::ChooseServer))
            )
            && let Some(id) = self.account_id()
            && let Some(account) = AccountsStore::read(cx)
                .account(&id)
                .filter(|a| a.has_credentials())
        {
            self.session
                .sign_in(account.credentials(), Some(server.to_owned()));
        }
    }

    fn panel_action(&self, cx: &Context<Self>) -> Option<PanelAction> {
        if self.session.mode() == ClientMode::Standard {
            return Some(PanelAction::button(
                "Show game",
                cx.listener(|this, _, _, cx| {
                    let mut rendering = this.automation.game_settings().rendering;
                    rendering.resume();
                    this.change_game_settings(
                        move |settings| settings.rendering.set(rendering.mode()),
                        cx,
                    )
                }),
            ));
        }
        self.account.as_ref()?;
        let view = cx.weak_entity();
        match self.login_status().ok()?? {
            ConnectionStatus::ChooseServer => Some(PanelAction::servers(view, cx.theme())),
            ConnectionStatus::LoggedOut
            | ConnectionStatus::Disconnected(_)
            | ConnectionStatus::Failed(_) => {
                Some(PanelAction::button("Log in", move |_, _, cx| {
                    if let Some(view) = view.upgrade() {
                        cx.defer(move |cx| {
                            Client::log_in(&view, cx);
                        });
                    }
                }))
            }
            ConnectionStatus::Online { .. } => {
                let action = client::SwitchMode {
                    view: view.entity_id(),
                    to: ClientMode::Standard,
                };
                Some(PanelAction::button(
                    action.to.switch_label(),
                    move |_, window, cx| {
                        window.dispatch_action(Box::new(action.clone()), cx);
                    },
                ))
            }
            ConnectionStatus::LoggingIn { .. }
            | ConnectionStatus::Joining { .. }
            | ConnectionStatus::Reconnecting(_) => None,
        }
    }
}

fn panel(title: SharedString, theme: &Theme) -> gpui::Div {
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
                .text_title(theme.typography)
                .text_color(theme.foreground)
                .child(title),
        )
}

fn switching_panel(
    title: SharedString,
    to: ClientMode,
    area: Size<Pixels>,
    window: &Window,
    theme: &Theme,
) -> gpui::Div {
    let typography = theme.typography;
    let label = to.switching_label();
    let gap = theme.space(1.5);
    let text_size = typography.body - px(1.0);
    let label_width = text_width(label, text_size, gpui::FontWeight::NORMAL, window, theme);
    let labeled = SWITCHING_SPINNER + gap + label_width + theme.space(4.0) <= area.width;
    panel(title, theme).when(
        typography.body_line + typography.secondary_line <= area.height,
        |panel| {
            panel.child(
                h_flex()
                    .h(typography.secondary_line)
                    .gap(gap)
                    .child(
                        Spinner::new("switching-spinner")
                            .label(label)
                            .color(theme.muted_foreground)
                            .size(SWITCHING_SPINNER),
                    )
                    .when(labeled, |row| {
                        row.child(
                            div()
                                .debug_selector(|| "switching-label".into())
                                .text_caption(typography)
                                .text_size(text_size)
                                .text_color(theme.muted_foreground)
                                .child(label),
                        )
                    }),
            )
        },
    )
}

fn minimal_rendering(
    title: SharedString,
    glance: &Glance,
    area: Size<Pixels>,
    window: &Window,
    theme: &Theme,
    action: Option<PanelAction>,
) -> gpui::Div {
    let typography = theme.typography;
    let button_gap = theme.space(3.0);
    let lines = typography.body_line + typography.secondary_line;
    let shows_status = lines <= area.height;
    let button_height = button_gap + theme.layout.control_xs;
    let action = action.filter(|action| {
        lines + button_height <= area.height
            && text_width(
                action.label,
                typography.secondary,
                gpui::FontWeight::MEDIUM,
                window,
                theme,
            ) + theme.space(4.0)
                + action.extra_width
                <= area.width
    });
    panel(title, theme)
        .when(shows_status, |panel| {
            panel.child(
                h_flex()
                    .w_full()
                    .px(theme.space(2.0))
                    .justify_center()
                    .child(glance::state(theme, glance.standing)),
            )
        })
        .when_some(
            glance.first_detail_line().filter(|detail| {
                let reserved = if action.is_some() {
                    button_height
                } else {
                    Pixels::ZERO
                };
                action.as_ref().is_none_or(|a| a.label != detail.as_str())
                    && lines + reserved + typography.secondary_line <= area.height
            }),
            |panel, detail| {
                panel.child(
                    div()
                        .w_full()
                        .px(theme.space(2.0))
                        .text_center()
                        .truncate()
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
            },
        )
        .when_some(action, |panel, action| {
            panel.child(
                div()
                    .debug_selector(|| "panel-action".into())
                    .mt(button_gap)
                    .child(action.control),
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

impl PlayerView {
    fn game_canvas(
        &self,
        game: gpui::Stateful<gpui::Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let this = cx.entity();
        let picture = self.picture().map(|frame| frame.layout);
        let expected = self.dialog_area.as_ref().map(|area| area.tile);
        let bounds = self.player_bounds;
        let unavailable = self.display.unavailable();
        let waiting = self.display.waiting();
        let cover_minimal = self.covering_minimal && !unavailable;
        game.when_some(self.status.as_ref().err().cloned(), |view, error| {
            let theme = cx.theme();
            view.bg(theme.background)
                .text_color(theme.foreground)
                .child(mira_ui::components::Empty::new("Couldn't start AQW", error))
        })
        .when(self.text_field_focused, |game| {
            game.key_context(shortcuts::GAME_TEXT)
        })
        .on_key_down(cx.listener(Self::key_down))
        .on_action(cx.listener(|this, _: &text_field::Copy, _, _| this.edit(Edit::Copy)))
        .on_action(cx.listener(|this, _: &text_field::Cut, _, _| this.edit(Edit::Cut)))
        .on_action(cx.listener(|this, _: &text_field::Paste, _, _| this.edit(Edit::Paste)))
        .on_action(cx.listener(|this, _: &text_field::SelectAll, _, _| this.edit(Edit::SelectAll)))
        .on_key_up(cx.listener(Self::key_up))
        .on_modifiers_changed(cx.listener(Self::modifiers_changed))
        .child(
            canvas(
                move |area, window, _| {
                    let bounds = if expected == Some(area) {
                        bounds
                    } else {
                        picture.map_or(area, |layout| {
                            input::frame_bounds(area, layout, window.scale_factor())
                        })
                    };
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, cx| paint(this, hitbox, window, cx),
            )
            .size_full(),
        )
        .when(
            (!matches!(self.loading, Loading::Done) || waiting && !cover_minimal)
                && self.status.is_ok(),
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
                .filter(|_| !cover_minimal && !unavailable && !waiting),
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
    }
}

impl Render for PlayerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .when(!self.tiled, |root| root.child(self.toolbar(cx)))
            .child(
                self.game
                    .clone()
                    .cached(gpui::StyleRefinement::default().flex_1().w_full().min_h_0()),
            )
    }
}

impl PlayerView {
    #[expect(
        clippy::disallowed_methods,
        reason = "Flash letterboxes the stage in black"
    )]
    fn game(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.sync_minimal_state();
        let lite = self.session.mode() == ClientMode::Lite;
        let show_panel = lite
            || self.switching()
            || (self.covering_minimal
                && !self.display.unavailable()
                && matches!(self.loading, Loading::Done)
                && self.status.is_ok());
        let inactive_tile = self.tiled && !self.selected;
        div()
            .id("game")
            .role(Role::Application)
            .aria_label("Game")
            .bg(gpui::black())
            .overflow_hidden()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .when(!lite && !self.switching(), |game| {
                self.game_canvas(game, window, cx)
            })
            .when(show_panel || inactive_tile, |view| {
                let panel = show_panel.then(|| {
                    let title = redacted::tab(self, cx);
                    if let Some(switch) = &self.switch {
                        return switching_panel(
                            title,
                            switch.to,
                            self.game_size,
                            window,
                            cx.theme(),
                        );
                    }
                    minimal_rendering(
                        title,
                        &self.glance(Instant::now(), cx),
                        self.game_size,
                        window,
                        cx.theme(),
                        self.panel_action(cx),
                    )
                });
                let this = cx.weak_entity();
                view.child(player_cover(inactive_tile, panel, move |event, _, cx| {
                    this.update(cx, |this, cx| {
                        if !this.tiled {
                            return;
                        }
                        if event.standard_click() && event.click_count() == 2 {
                            cx.emit(TabRequest::ShowSingle);
                        } else if !this.selected {
                            if !lite && !this.covering_minimal {
                                this.mouse.select_tile();
                            }
                            cx.emit(TabRequest::Select);
                        }
                    })
                    .ok();
                }))
            })
            .into_any_element()
    }
}

impl Focusable for PlayerView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.open_dialog(cx)
            .and_then(|dialog| dialog.last())
            .unwrap_or_else(|| self.focus.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.body())]
enum StartError {
    MissingCredentials,
    MountFailed,
}

impl StartError {
    fn body(self) -> &'static str {
        match self {
            Self::MissingCredentials => {
                "Save a username and password for this account before logging in."
            }
            Self::MountFailed => "Close this tab and open a new one.",
        }
    }

    fn of(error: &anyhow::Error) -> Self {
        error.downcast_ref().copied().unwrap_or(Self::MountFailed)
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
    use crate::tabs::{
        jobs::ScriptPhase,
        presence::{Login, ScriptState, Summary},
    };
    use gpui::{MouseButton, size};

    #[gpui::test]
    fn signing_in_again_does_not_replace_unsaved_script_options(cx: &mut gpui::TestAppContext) {
        use crate::automation::watchdog::WatchdogAction;
        use crate::settings::save::SaveState;
        let root = tempfile::tempdir().unwrap();
        let id = AccountId::of("alice");
        cx.update(|cx| {
            mira_ui::init(cx);
            account_settings::init(root.path().into(), cx);
            account_settings::change(&id, cx, |s| s.scripts.safe_start_stop = false);
        });
        cx.run_until_parked();
        let lock = crate::data_file::block_replacement(root.path().join("alice/settings.json"));
        cx.update(|cx| {
            account_settings::change(&id, cx, |s| {
                s.scripts.safe_start_stop = true;
                s.scripts.stalled.minutes = 30;
                s.scripts.every.action = Some(WatchdogAction::Restart);
                s.options.game.hide_players = true;
                s.options.relogin.delay_seconds = 12;
                s.options.auto_attack_profile = Some("Boss".into());
            })
        });
        cx.run_until_parked();
        drop(lock);

        let (tab, cx) = cx.add_window_view(PlayerView::detached);
        tab.update(cx, |view, cx| {
            PlayerView::watch_script_options(&view.automation, cx);
            view.use_account_settings(id.clone(), cx);
            assert!(!view.automation.scripts().safe_start_stop);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(matches!(
                account_settings::save_state(cx),
                SaveState::Failed(_)
            ));
            account_settings::retry(cx);
        });
        cx.run_until_parked();
        assert!(cx.update(|_, cx| account_settings::get(&id, cx).scripts.safe_start_stop));
        tab.update(cx, |view, cx| {
            view.change_script_options(|s| {
                s.restart_after_reconnect = true;
                s.stalled.action = Some(WatchdogAction::Relogin);
                s.every.minutes = 60;
            });
            view.change_game_settings(|s| s.anti_afk = true, cx);
            view.change_auto_relogin(|s| s.retries = 5, cx);
            view.change_auto_attack(|s| s.enabled = true, cx);
        });
        cx.run_until_parked();
        let saved = cx.update(|_, cx| account_settings::get(&id, cx));
        assert!(saved.scripts.restart_after_reconnect);
        assert!(saved.scripts.safe_start_stop);
        assert_eq!(saved.scripts.stalled.minutes, 30);
        assert_eq!(saved.scripts.stalled.action, Some(WatchdogAction::Relogin));
        assert_eq!(saved.scripts.every.minutes, 60);
        assert_eq!(saved.scripts.every.action, Some(WatchdogAction::Restart));
        assert!(saved.options.game.anti_afk);
        assert!(saved.options.game.hide_players);
        assert_eq!(saved.options.relogin.retries, 5);
        assert_eq!(saved.options.relogin.delay_seconds, 12);
        assert_eq!(saved.options.auto_attack_profile.as_deref(), Some("Boss"));
    }

    fn online() -> Glance {
        Glance::open(&Summary::test(Login::Online, None), None, Instant::now())
    }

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
                                &online(),
                                size(px(420.0), px(240.0)),
                                window,
                                cx.theme(),
                                Some(PanelAction::button(
                                    "Show game",
                                    cx.listener(|grid, _, _, cx| {
                                        grid.resumed = true;
                                        cx.notify();
                                    }),
                                )),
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

    pub(super) const TILE_SIZES: [(f32, f32); 7] = [
        (376.0, 275.0),
        (188.0, 137.0),
        (125.0, 91.0),
        (94.0, 69.0),
        (80.0, 53.0),
        (60.0, 40.0),
        (48.0, 32.0),
    ];

    struct MinimalTiles;

    impl Render for MinimalTiles {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let summary = |phase: ScriptPhase| {
                let script = ScriptState::test("/s/daily.ts", phase, None);
                Summary {
                    activity: Some("18/50 Bone Dust".into()),
                    ..Summary::test(Login::Online, Some(script))
                }
            };
            let glance = |phase| Glance::open(&summary(phase), None, Instant::now());
            let running = glance(ScriptPhase::Running);
            let waiting = glance(ScriptPhase::NeedsInput);
            div()
                .size_full()
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .bg(theme.border)
                .children(TILE_SIZES.into_iter().flat_map(|(width, height)| {
                    let area = size(px(width), px(height));
                    [("Artix", &running), ("Legion Revenant Farmer 02", &waiting)]
                        .map(|(title, glance)| {
                            minimal_rendering(
                                title.into(),
                                glance,
                                area,
                                window,
                                &theme,
                                Some(PanelAction::button("Show game", |_, _, _| {})),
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
                    mira_ui::click(cx, owner, button, x, y);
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

    type Draw = fn(Size<Pixels>, &mut Window, &mut App) -> gpui::AnyElement;

    fn appears_only_where_it_fits(
        cx: &mut gpui::TestAppContext,
        selector: &'static str,
        too_small: Size<Pixels>,
        draw: Draw,
    ) {
        struct Tile {
            area: Size<Pixels>,
            draw: Draw,
        }
        impl Render for Tile {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .relative()
                    .w(self.area.width)
                    .h(self.area.height)
                    .child((self.draw)(self.area, window, cx))
            }
        }
        cx.update(mira_ui::init);
        let (tile, cx) = cx.add_window_view(|_, _| Tile {
            area: Size::default(),
            draw,
        });
        let mut bounds_in = |area: Size<Pixels>| {
            tile.update(cx, |tile, cx| {
                tile.area = area;
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds(selector)
        };
        let whole = bounds_in(size(px(420.0), px(240.0))).expect("room for the element");
        assert_eq!(bounds_in(too_small), None);
        for side in (8..=160).step_by(2).map(|side| px(side as f32)) {
            for area in [size(side, px(240.0)), size(px(420.0), side)] {
                if let Some(shown) = bounds_in(area) {
                    assert_eq!(shown.size, whole.size, "squeezed in {area:?}");
                    assert!(
                        shown.origin.x >= px(0.0)
                            && shown.origin.y >= px(0.0)
                            && shown.right() <= area.width
                            && shown.bottom() <= area.height,
                        "{shown:?} spills out of {area:?}"
                    );
                }
            }
        }
    }

    #[gpui::test]
    fn show_game_appears_only_where_it_fits(cx: &mut gpui::TestAppContext) {
        appears_only_where_it_fits(
            cx,
            "panel-action",
            size(px(80.0), px(53.0)),
            |area, window, cx| {
                minimal_rendering(
                    "Artix".into(),
                    &online(),
                    area,
                    window,
                    cx.theme(),
                    Some(PanelAction::button("Show game", |_, _, _| {})),
                )
                .into_any_element()
            },
        );
    }

    #[gpui::test]
    fn the_switching_label_shows_only_where_it_fits(cx: &mut gpui::TestAppContext) {
        appears_only_where_it_fits(
            cx,
            "switching-label",
            size(px(94.0), px(69.0)),
            |area, window, cx| {
                switching_panel(
                    "Artix".into(),
                    ClientMode::Standard,
                    area,
                    window,
                    cx.theme(),
                )
                .into_any_element()
            },
        );
    }

    #[gpui::test]
    fn the_loading_label_shows_only_where_it_fits(cx: &mut gpui::TestAppContext) {
        appears_only_where_it_fits(
            cx,
            "loading-label",
            size(px(68.0), px(48.0)),
            |area, window, cx| {
                loading(Loading::Percent(100), area, window, cx.theme()).into_any_element()
            },
        );
    }
}
