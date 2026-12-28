mod backends;
pub(crate) mod context_menu;
mod executor;
pub(crate) mod extras;
#[cfg(test)]
pub(crate) mod lite_tests;
mod pacing;
pub(crate) mod shared_objects;
pub(crate) mod stats;
mod surface;
pub(crate) mod view;

use std::{
    num::NonZeroU32,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use ruffle_core::{
    FloatDuration, Player, PlayerBuilder, StageScaleMode, backend::ui::MouseCursor,
    config::Letterbox, context::UpdateContext, external::ExternalInterfaceProvider,
    tag_utils::SwfMovie,
};
use ruffle_render::backend::RenderBackend;

use crate::{
    army::Armies,
    automation::{
        anti_afk, anti_counter, auto_attack, auto_relogin, auto_zone, boosts, drops, game_settings,
        packets::{self as packet_capture, PacketOutbox},
        quests::{self, QuestRegistryState},
        register_items,
        settings::Automation,
        sign_in::{self, ConnectionStatus},
        spammer, watchdog,
    },
    bridge::{self, BridgeError, Event, Packets},
    domain::{
        CombatCooldown,
        auth::{Credentials, LOGIN_GATE, LastLogin, Logins, Request as AuthRequest},
        bank,
        counter_attack::{self, CounterAttacks},
        grabber::{self, GrabJob},
        packets::{self, PacketTarget},
        player,
        profiles::ProfileLibrary,
        retreat,
        roster::Viewer,
        server_clock,
        world::{self, Location},
    },
    net,
    scripting::{self, Calls, GameSession, ToPlayer},
    session::Session,
};
use backends::{Headless, Navigator, Storage, Ui};
use context_menu::{ContextMenu, MenuSelection, PlayerInput};
use executor::Executor;
pub(crate) use surface::Surface;
use view::{Effect, FrameLayout, ViewEvent, Viewport};

pub(crate) enum Msg {
    Resize(Viewport, Option<surface::Frames>),
    Hide,
    View(ViewEvent),
    MenuClosed(Option<MenuSelection>),
    ReleaseKeys,
    Frame,
    Poll(async_task::Runnable),
    Script(ToPlayer),
    Command(Command),
    FullScreen(bool),
    SignIn {
        credentials: Credentials,
        server: Option<String>,
    },
    ChooseServer(String),
    Relog,
    Resume(LastLogin),
    CurrentLogin(tokio::sync::oneshot::Sender<Option<LastLogin>>),
    Wake,
    Stop,
}

pub(crate) enum Output {
    Menu(ContextMenu),
    AutoRelogin(auto_relogin::Report),
    FrameClock(bool),
    Cursor(MouseCursor),
    TextFieldFocused(bool),
    FullScreen(bool),
    Loading(u8),
    Loaded,
    Location(Option<world::Arrival>),
    Connection(ConnectionStatus),
    Beep,
    Link(url::Url),
    Watchdog(watchdog::Fired),
}

#[derive(Clone)]
pub(crate) enum Command {
    JumpChoices {
        here: Location,
        include_cells: bool,
        reply: async_channel::Sender<Option<world::JumpChoices>>,
    },
    Jump {
        cell: String,
        pad: String,
    },
    SendPacket {
        target: PacketTarget,
        packet: String,
        sent: async_channel::Sender<Result<packets::Delivery, BridgeError>>,
    },
    OpenBank,
    ReloadMap(async_channel::Sender<Result<bool, BridgeError>>),
    SetSpawnPoint,
    FetchBoosts(async_channel::Sender<Result<boosts::Fetched, BridgeError>>),
    TakeBoosts {
        picked: Vec<boosts::Owned>,
        missed: async_channel::Sender<Result<Vec<String>, BridgeError>>,
    },
    QuestPickups {
        after: QuestRegistryState,
        waiting: async_channel::Sender<Result<Vec<drops::Waiting>, BridgeError>>,
    },
    Grabber(GrabJob),
    Retreat(async_channel::Sender<Result<bool, BridgeError>>),
}

#[derive(Clone)]
pub(crate) struct Inbox {
    messages: mpsc::Sender<Msg>,
    shown_at: Arc<Mutex<Option<Instant>>>,
}

impl Inbox {
    pub(crate) fn post(&self, msg: Msg) {
        let _ = self.messages.send(msg);
    }

    pub(crate) fn request_frame(&self, shown_at: Instant) {
        if self.shown_at.lock().unwrap().replace(shown_at).is_none() {
            self.post(Msg::Frame);
        }
    }
}

pub(crate) struct Shutdown;

pub(crate) const UNEXPECTED_EXIT: &str = "The player exited unexpectedly.";

// Tab work ends as soon as shutdown starts or the player fails. Storage
// still follows Runtime::until_stop so final saves can finish in order.
#[derive(Clone, Default)]
pub(crate) struct PlayerExit(Arc<ExitState>);

#[derive(Default)]
struct ExitState {
    result: OnceLock<Result<Shutdown, String>>,
    exited: tokio::sync::Notify,
}

impl PlayerExit {
    pub(crate) fn fail(&self, reason: impl ToString) {
        self.0.result.get_or_init(|| Err(reason.to_string()));
        self.0.exited.notify_waiters();
    }

    fn shutdown(&self) {
        let _ = self.0.result.set(Ok(Shutdown));
        self.0.exited.notify_waiters();
    }

    pub(crate) fn stopped(&self) -> bool {
        self.0.result.get().is_some()
    }

    pub(crate) async fn wait(&self) {
        let exited = self.0.exited.notified();
        if !self.stopped() {
            exited.await;
        }
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.0.result.get()?.as_ref().err().map(String::as_str)
    }
}

// Dropping an unanswered call can finish a script on another thread before
// the UI receives the player exit. Publish the reason before freeing calls.
struct PlayerCalls<'a> {
    exit: &'a PlayerExit,
    bridge: &'a Session,
    scripts: Calls,
}

impl PlayerCalls<'_> {
    fn fail(&self, reason: impl ToString) {
        // Cancelling a suspended task can call back into the game from Drop.
        self.bridge.detach();
        self.exit.fail(reason);
    }

    fn finish(self, result: &anyhow::Result<Shutdown>) {
        if let Err(error) = result {
            self.fail(error);
        }
    }
}

impl Drop for PlayerCalls<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.fail(UNEXPECTED_EXIT);
        }
    }
}

pub(crate) struct PlayerLaunch {
    pub(crate) preferences: crate::settings::Player,
    pub(crate) storage: Option<shared_objects::PlayerStorage>,
    pub(crate) network: Arc<net::PlayerNetwork>,
    pub(crate) outputs: async_channel::Sender<Output>,
    pub(crate) captured: PacketOutbox,
    pub(crate) stats: tokio::sync::watch::Sender<Option<stats::Report>>,
    pub(crate) automation: Automation,
    pub(crate) extras: tokio::sync::watch::Receiver<extras::Presentation>,
    pub(crate) profiles: tokio::sync::watch::Receiver<Arc<ProfileLibrary>>,
    pub(crate) armies: Armies,
    pub(crate) roster: Viewer,
    pub(crate) span: tracing::Span,
    pub(crate) previous: Option<tokio::sync::watch::Receiver<()>>,
}

pub(crate) struct Runtime {
    inbox: Inbox,
    pub(crate) exit: PlayerExit,
    running: Option<tokio::sync::watch::Sender<()>>,
    writes: Option<shared_objects::SaveOrder>,
    finished: tokio::sync::watch::Receiver<()>,
    viewport: Option<Viewport>,
}

impl Runtime {
    pub(crate) fn spawn(
        mut launch: PlayerLaunch,
        exited: tokio::sync::oneshot::Sender<anyhow::Result<Shutdown>>,
    ) -> std::io::Result<(Self, crate::worker::Worker)> {
        let (tx, rx) = mpsc::channel();
        let inbox = Inbox {
            messages: tx,
            shown_at: Arc::default(),
        };
        let outbox = inbox.clone();
        let exit = PlayerExit::default();
        let worker_exit = exit.clone();
        let (running, active) = tokio::sync::watch::channel(());
        let writes = launch
            .storage
            .as_ref()
            .map(|storage| storage.writes.clone());
        let (finishing, finished) = tokio::sync::watch::channel(());
        let worker = crate::worker::Worker::spawn("mira-player", move || {
            // Login must follow the previous socket closing, even after a rapid second switch.
            if let Some(mut previous) = launch.previous.take() {
                let _ = futures::executor::block_on(previous.changed());
            }
            let _session = launch.span.clone().entered();
            let result = run(launch, active, &rx, &worker_exit, outbox, finishing.clone());
            if let Err(error) = &result {
                worker_exit.fail(error);
                tracing::error!(%error, "player failed");
            }
            let _ = exited.send(result);
        })?;
        Ok((
            Self {
                inbox,
                exit,
                running: Some(running),
                writes,
                finished,
                viewport: None,
            },
            worker,
        ))
    }

    pub(crate) fn finished(&self) -> tokio::sync::watch::Receiver<()> {
        self.finished.clone()
    }

    pub(crate) fn current_login(&self) -> tokio::sync::oneshot::Receiver<Option<LastLogin>> {
        let (send, recv) = tokio::sync::oneshot::channel();
        self.inbox.post(Msg::CurrentLogin(send));
        recv
    }

    pub(crate) fn is_lite(&self) -> bool {
        self.writes.is_none()
    }

    pub(crate) fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            self.exit.shutdown();
            if let Some(writes) = &self.writes {
                writes.close();
            }
            drop(running);
            self.inbox.post(Msg::Stop);
        }
    }

    pub(crate) fn closing(&self) -> bool {
        self.running.is_none()
    }

    pub(crate) fn until_stop(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        self.running.as_ref().map(|running| running.subscribe())
    }

    pub(crate) fn send(&self, event: ViewEvent) {
        self.inbox.post(Msg::View(event));
    }

    pub(crate) fn resize(&mut self, viewport: Viewport) {
        if self.viewport.replace(viewport) != Some(viewport) {
            self.inbox.post(Msg::Resize(viewport, None));
        }
    }

    pub(crate) fn prepare_frame(&mut self, viewport: Viewport) -> async_channel::Receiver<Surface> {
        let (request, waiter) = async_channel::bounded(1);
        self.viewport = Some(viewport);
        self.inbox.post(Msg::Resize(viewport, Some(request)));
        waiter
    }

    pub(crate) fn hide(&self) {
        self.inbox.post(Msg::Hide);
    }

    pub(crate) fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }

    pub(crate) fn close_menu(&self, selection: Option<MenuSelection>) {
        self.inbox.post(Msg::MenuClosed(selection));
    }

    pub(crate) fn release_keys(&self) {
        self.inbox.post(Msg::ReleaseKeys);
    }

    pub(crate) fn command(&self, command: Command) {
        self.inbox.post(Msg::Command(command));
    }

    pub(crate) fn set_full_screen(&self, full: bool) {
        self.inbox.post(Msg::FullScreen(full));
    }

    pub(crate) fn sign_in(&self, credentials: Credentials, server: Option<String>) {
        self.inbox.post(Msg::SignIn {
            credentials,
            server,
        });
    }

    pub(crate) fn relog(&self) {
        self.inbox.post(Msg::Relog);
    }
}

#[cfg(test)]
impl Runtime {
    pub(crate) fn fail_with_pending_call(&self, message: ToPlayer, error: anyhow::Error) {
        let mut calls = PlayerCalls {
            exit: &self.exit,
            bridge: &Session::default(),
            scripts: Calls::new(
                crate::worker::LocalTasks::new(|task| {
                    task.run();
                }),
                Automation::default(),
            ),
        };
        calls.scripts.handle(message, |call, _| async move {
            let _call = call;
            std::future::pending::<()>().await;
        });
        calls.finish(&Err(error));
    }

    pub(crate) fn detached() -> Self {
        let (runtime, received) = Self::observed();
        std::mem::forget(received);
        runtime
    }

    pub(crate) fn detached_lite() -> Self {
        let mut runtime = Self::detached();
        runtime.writes = None;
        runtime
    }

    pub(crate) fn observed_lite() -> (Self, mpsc::Receiver<Msg>) {
        let (mut runtime, received) = Self::observed();
        runtime.writes = None;
        (runtime, received)
    }

    pub(crate) fn observed() -> (Self, mpsc::Receiver<Msg>) {
        let (messages, received) = mpsc::channel();
        let runtime = Self {
            exit: PlayerExit::default(),
            inbox: Inbox {
                messages,
                shown_at: Arc::default(),
            },
            running: Some(tokio::sync::watch::channel(()).0),
            writes: Some(Default::default()),
            finished: tokio::sync::watch::channel(()).1,
            viewport: None,
        };
        (runtime, received)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    launch: PlayerLaunch,
    active: tokio::sync::watch::Receiver<()>,
    rx: &mpsc::Receiver<Msg>,
    exit: &PlayerExit,
    inbox: Inbox,
    finishing: tokio::sync::watch::Sender<()>,
) -> anyhow::Result<Shutdown> {
    let PlayerLaunch {
        preferences,
        storage,
        network,
        outputs,
        captured,
        stats,
        automation,
        extras,
        profiles,
        armies,
        roster,
        span: _,
        previous: _,
    } = launch;
    let mut initial_login = None;
    let graphics = if let Some(storage) = storage {
        let writes = storage.writes.clone();
        let Some(folder) = futures::executor::block_on(storage.open(active))? else {
            return Ok(Shutdown);
        };
        let storage = Storage::new(folder, writes);
        let mut pacing = pacing::Pacing::new(Instant::now());
        let mut full_screen = false;
        let (viewport, frames) = loop {
            match rx.recv()? {
                Msg::Resize(viewport, presented) => break (viewport, presented),
                Msg::View(ViewEvent::Visible(visible)) => pacing.visible = visible,
                login @ (Msg::SignIn { .. } | Msg::Resume(_)) => initial_login = Some(login),
                Msg::Stop => return Ok(Shutdown),
                Msg::FullScreen(full) => full_screen = full,
                _ => {}
            }
        };
        Some((storage, pacing, full_screen, viewport, frames))
    } else {
        None
    };
    let runtime = network.io.handle()?;
    let _timers = runtime.enter();
    let net = network.open_player(runtime.clone(), finishing)?;
    let executor = Executor::new(inbox.clone());
    let shutdown = executor.cancel_on_drop(rx);
    let (bridge, regular) = match graphics {
        Some(graphics) => (Session::default(), Some((graphics, net))),
        None => (Session::lite(net), None),
    };
    let (anti_afk, refresh_afk) = anti_afk::run(
        bridge.clone(),
        subscribe(&bridge),
        automation.watch_anti_afk(),
    );
    let (auto_zone, refresh_zones) = auto_zone::run(
        bridge.clone(),
        subscribe(&bridge),
        automation.watch_auto_zone(),
        auto_zone::random_point,
    );
    let counter_attacks = CounterAttacks::new(automation.game_settings().anti_counter, {
        let bridge = bridge.clone();
        move || bridge.subscribe_unbounded(counter_attack::wants)
    });
    let (anti_counter, refresh_counters) = anti_counter::run(
        bridge.clone(),
        automation.watch_game_settings(),
        counter_attacks.clone(),
    );
    let beeps = outputs.clone();
    let (drops, refresh_drops) = drops::run(
        bridge.clone(),
        subscribe(&bridge),
        automation.watch_drops(),
        automation.watch_quests(),
        move || {
            let _ = beeps.try_send(Output::Beep);
        },
        {
            let automation = automation.clone();
            move |released: &[i32]| {
                automation.update_drops(|state| {
                    state.held.retain(|id| !released.contains(id));
                });
            }
        },
        {
            let automation = automation.clone();
            move |names: &[String]| automation.report_quest_items(names.to_vec())
        },
    );
    let logins = Logins::gated(&LOGIN_GATE);
    // Independent loopback servers have no shared login rate limit.
    #[cfg(test)]
    let logins = if network.is_offline() {
        Logins::default()
    } else {
        logins
    };
    let session = Rc::new(GameSession {
        bridge: bridge.clone(),
        logins: Rc::new(logins),
        armies,
        roster,
        counter_attacks,
        cooldown: CombatCooldown::default(),
        profiles,
    });
    executor.spawn_when_ready(&bridge, anti_afk);
    executor.spawn_when_ready(&bridge, auto_zone);
    executor.spawn_when_ready(&bridge, anti_counter);
    executor.spawn_when_ready(&bridge, drops);
    let mut calls = PlayerCalls {
        exit,
        bridge: &bridge,
        scripts: Calls::new(executor.local.clone(), automation.clone()),
    };
    let before_dispatch = move || {
        refresh_afk();
        refresh_zones();
        refresh_counters();
        refresh_drops();
    };
    let mut handle = |message: Msg| {
        match message {
            Msg::Poll(task) => {
                task.run();
            }
            Msg::Script(message) => calls.scripts.handle(message, |call, state| {
                scripting::answer(session.clone(), state, call)
            }),
            Msg::SignIn {
                credentials,
                server,
            } => session.logins.request(AuthRequest::SignIn {
                credentials,
                server,
            }),
            Msg::ChooseServer(server) => {
                // Use the login that produced this roster, including manual sign-ins.
                if let Some(credentials) = bridge::Loader::credentials(&bridge)
                    && crate::domain::auth::server_selection_shown(&bridge) == Ok(true)
                {
                    let report = auto_relogin::Report::LoginCaptured(credentials.username.clone());
                    session.logins.resume(LastLogin {
                        credentials,
                        server,
                    });
                    let _ = outputs.try_send(Output::AutoRelogin(report));
                }
            }
            Msg::Resume(login) => session.logins.resume(login),
            Msg::Relog => session.logins.request(AuthRequest::Relog),
            Msg::CurrentLogin(reply) => {
                let _ = reply.send(session.logins.last());
            }
            Msg::Command(command) => executor.spawn_local(run_command(
                bridge.clone(),
                automation.clone(),
                session.cooldown.clone(),
                command,
            )),
            other => return Some(other),
        }
        None
    };

    if let Some(login) = initial_login {
        handle(login);
    }

    let Some(((storage, mut pacing, full_screen, viewport, mut frames), net)) = regular else {
        install_background_tasks(&executor, None, &session, &automation, &outputs, captured);
        let driver = bridge.clone();
        executor.spawn_local(async move {
            driver.drive(before_dispatch).await;
        });
        let result = loop {
            match rx.recv() {
                Ok(message) => {
                    if matches!(handle(message), Some(Msg::Stop)) {
                        break Ok(Shutdown);
                    }
                }
                Err(error) => break Err(error.into()),
            }
        };
        bridge.detach();
        calls.finish(&result);
        drop(shutdown);
        return result;
    };
    let movie = SwfMovie::from_data(
        include_bytes!("../../assets/loader.swf"),
        "file:///mira/loader.swf".into(),
        None,
        None,
    )?;
    pacing.minimal = automation.minimal_rendering();
    let output = Rc::new(surface::Output::default());
    let player = PlayerBuilder::new()
        .with_boxed_renderer(renderer(&output, viewport, pacing.minimal)?)
        .with_navigator(Navigator::new(
            bridge.clone(),
            net,
            executor.clone(),
            outputs.clone(),
        ))
        .with_boxed_audio(Box::new(backends::audio::audio()))
        .with_external_interface(Box::new(PlayerEvents {
            bridge: bridge.clone(),
            before_dispatch,
        }))
        .with_ui(Ui::new(
            arboard::Clipboard::new()?,
            outputs.clone(),
            full_screen,
        ))
        .with_storage(Box::new(storage))
        .with_viewport_dimensions(viewport.width(), viewport.height(), viewport.scale())
        .with_autoplay(true)
        .with_letterbox(Letterbox::On)
        .with_fullscreen(full_screen)
        .with_movie(movie)
        .build();
    {
        let mut player = player.lock().unwrap();
        // Ruffle clears to white until it reads the movie's background tag; a preset color replaces that tag.
        player.set_background_color(Some(ruffle_core::Color::BLACK));
        player.set_mouse_in_stage(false);
    }
    bridge.attach(&player);
    let listeners = extras::Listeners::new(bridge.clone());
    executor.spawn_local(
        listeners
            .clone()
            .run(bridge.subscribe(extras::wants), extras),
    );
    let world = install_background_tasks(
        &executor,
        Some(&player),
        &session,
        &automation,
        &outputs,
        captured,
    );
    player
        .lock()
        .unwrap()
        .set_frame_interpolation(preferences.smooth_motion);
    let mut open_menu = None;
    let mut input = PlayerInput::new(bridge.clone());
    let mut stats = stats::Collector::new(stats, preferences.performance_stats);
    let mut last_tick = Instant::now();
    let mut frame_clock_enabled = false;
    let mut layout = FrameLayout::new(viewport, None);
    let mut was_redacting = false;
    pacing.shown = frames.is_some();
    pacing.resized = pacing.shown;
    let mut retrying = false;
    let mut wait = Duration::ZERO;
    let mut effects = Vec::new();
    let result = 'running: loop {
        let mut frame_shown_at = None;
        let mut resize = None;
        let deadline = Instant::now() + wait;
        let message = match rx.recv_timeout(wait) {
            Ok(msg) => Some(msg),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(error @ mpsc::RecvTimeoutError::Disconnected) => break Err(error.into()),
        };
        let mut message = message;
        loop {
            match message.and_then(&mut handle) {
                Some(Msg::Stop) => break 'running Ok(Shutdown),
                Some(Msg::FullScreen(full)) => Ui::follow_window(&mut player.lock().unwrap(), full),
                Some(Msg::Hide) => {
                    pacing.shown = false;
                    frames = None;
                    surface::release_idle_buffers(&mut player.lock().unwrap());
                }
                Some(Msg::Resize(_, Some(ref request))) if request.is_closed() => {}
                Some(Msg::Resize(next, request)) => {
                    resize = Some((next, request));
                    break;
                }
                Some(Msg::Frame) => frame_shown_at = inbox.shown_at.lock().unwrap().take(),
                Some(Msg::View(event))
                    if open_menu.is_some()
                        && !matches!(
                            event,
                            ViewEvent::Focus(_) | ViewEvent::Visible(_) | ViewEvent::Throttle(_)
                        ) => {}
                Some(Msg::View(event)) => {
                    let mut locked = player.lock().unwrap();
                    view::translate(event, layout.viewport, &mut effects);
                    for effect in effects.drain(..) {
                        match effect {
                            Effect::Event(event) => {
                                if let Some(menu) = input.handle_event(&mut locked, event) {
                                    let smooth_motion = locked.frame_interpolation();
                                    drop(locked);
                                    let map_load =
                                        bridge.pending_map_load().unwrap_or_else(|error| {
                                            tracing::warn!(%error, "couldn't check the map load");
                                            None
                                        });
                                    let context_menu = ContextMenu {
                                        items: menu.items.clone(),
                                        at: menu.position(layout.viewport),
                                        can_retry_map: map_load.is_some(),
                                        smooth_motion,
                                        stats: stats.enabled,
                                    };
                                    if outputs.try_send(Output::Menu(context_menu)).is_ok() {
                                        open_menu = Some((menu, map_load));
                                    } else {
                                        menu.close(&mut player.lock().unwrap(), None);
                                    }
                                    break;
                                }
                            }
                            Effect::MouseInStage(inside) => locked.set_mouse_in_stage(inside),
                            Effect::Visible(visible) => pacing.visible = visible,
                            Effect::Throttle(throttle) => {
                                pacing.set_throttle(throttle, Instant::now())
                            }
                        }
                    }
                }
                Some(Msg::ReleaseKeys) => input.release_keys(&mut player.lock().unwrap()),
                Some(Msg::MenuClosed(selection)) => {
                    if let Some((menu, map_load)) = open_menu.take() {
                        menu.close(&mut player.lock().unwrap(), selection);
                        match (selection, map_load) {
                            (Some(MenuSelection::Stats), _) => stats.enabled = !stats.enabled,
                            (Some(MenuSelection::RetryMapLoad), Some(load)) => {
                                if let Err(error) = bridge::world::retry_map_load(&bridge, &load) {
                                    tracing::warn!(%error, "couldn't retry map load");
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                break;
            }
            message = rx.try_recv().ok();
            if message.is_none() {
                break;
            }
        }
        let now = Instant::now();
        let rendering = automation.rendering();
        let minimal = rendering.minimal();
        if let Some((next, request)) = resize {
            frames = request;
            pacing.shown = frames.is_some();
            pacing.resized = pacing.shown;
            retrying = false;
            let next = FrameLayout::new(next, layout.stage);
            if next.viewport != layout.viewport {
                player
                    .lock()
                    .unwrap()
                    .set_viewport_dimensions(next.viewport.dimensions());
            }
            layout = next;
        }
        if minimal != pacing.minimal {
            let next = match renderer(&output, layout.viewport, minimal) {
                Ok(next) => next,
                Err(error) => break Err(error),
            };
            drop(player.lock().unwrap().replace_renderer(next));
            pacing.minimal = minimal;
            if !minimal {
                pacing.resized = true;
                let _ = bridge::flash::call_game_function0(&bridge, "world.applySmoothBG");
            }
        }
        listeners.set_visible(pacing.presenting());
        if pacing.refresh_interface(now, rendering.mode()) && automation.online() {
            world.refresh_interface();
        }
        let mut player = player.lock().unwrap();
        stats.configure(&mut player, &pacing);
        let clock = frame_shown_at.unwrap_or(now).max(last_tick);
        player.tick(FloatDuration::from_std(clock - last_tick));
        backends::audio::follow_game_volume(&mut player);
        last_tick = clock;
        automation.observe_frame_rate(player.frame_rate());
        let interpolating = player.interpolating();
        let frame_clock = pacing.frame_clock(interpolating);
        if frame_clock != frame_clock_enabled {
            let _ = outputs.try_send(Output::FrameClock(frame_clock));
            frame_clock_enabled = frame_clock;
        }
        let redacting = listeners.redacting();
        if redacting && !was_redacting {
            pacing.resized = true;
        }
        was_redacting = redacting;
        let force_full_render = pacing.resized;
        if let Some(stream) = &frames
            && !stream.is_closed()
            && output.has_capacity()
            && pacing.draw(
                now,
                player.needs_render() || force_full_render,
                interpolating,
                frame_shown_at.is_some(),
            )
        {
            let fit = stage_fit(&mut player);
            // The movie can first report its size on the tick that loads it.
            // Fit before drawing so that frame already has the right pixels.
            if fit != layout.stage {
                let next = FrameLayout::new(layout.slot, fit);
                if next.viewport != layout.viewport {
                    player.set_viewport_dimensions(next.viewport.dimensions());
                }
                layout = next;
            }
            if output.render(&mut player, stream, layout, force_full_render, redacting) {
                retrying = false;
            } else if retrying {
                frames = None;
                pacing.shown = false;
            } else {
                retrying = true;
                pacing.resized = true;
            }
        }
        stats.sample(&mut player, layout.viewport.dimensions());
        wait = player.time_til_next_frame();
    };
    calls.finish(&result);
    drop(shutdown);
    result
}

struct PlayerEvents<F> {
    bridge: Session,
    before_dispatch: F,
}

impl<F: Fn()> ExternalInterfaceProvider for PlayerEvents<F> {
    fn call_method(
        &self,
        context: &mut UpdateContext<'_>,
        name: &str,
        args: &[bridge::Value],
    ) -> bridge::Value {
        (self.before_dispatch)();
        self.bridge.call_method(context, name, args)
    }

    fn on_callback_available(&self, name: &str) {
        self.bridge.on_callback_available(name);
    }

    fn get_id(&self) -> Option<String> {
        self.bridge.get_id()
    }
}

fn subscribe<F: Fn(&Event) -> bool + 'static>(
    bridge: &Session,
) -> impl Fn(F) -> bridge::Subscription + 'static {
    let bridge = bridge.clone();
    move |wants| bridge.subscribe(wants)
}

fn install_background_tasks(
    executor: &Executor,
    player: Option<&Arc<Mutex<Player>>>,
    session: &GameSession,
    automation: &Automation,
    outputs: &async_channel::Sender<Output>,
    captured: PacketOutbox,
) -> Rc<game_settings::World<Session>> {
    let GameSession {
        bridge,
        logins,
        counter_attacks,
        cooldown,
        profiles,
        ..
    } = session;
    let reports = outputs.clone();
    let report = move |report| {
        let _ = reports.try_send(Output::AutoRelogin(report));
    };
    executor.spawn_local(
        cooldown
            .clone()
            .track(bridge.clone(), bridge.subscribe(CombatCooldown::wants)),
    );
    let reported = outputs.clone();
    let online = automation.clone();
    let controller = sign_in::ConnectionController::new(
        logins.clone(),
        bridge.subscribe(sign_in::wants),
        bridge.watch_connection_dialog(),
        automation.watch_auto_relogin(),
        move |status| {
            online.set_online(matches!(status, ConnectionStatus::Online { .. }));
            let _ = reported.try_send(Output::Connection(status));
        },
        report,
    );
    executor.spawn_when_ready(bridge, controller.run(bridge.clone()));
    executor.spawn_local(server_clock::watch(
        Packets::subscribe(|wants| bridge.subscribe(wants)),
        chrono::Utc::now,
    ));
    executor.spawn_when_ready(
        bridge,
        auto_attack::run(
            bridge.clone(),
            automation.watch_auto_attack(),
            counter_attacks.clone(),
            subscribe(bridge),
            profiles.clone(),
        ),
    );
    executor.spawn_when_ready(
        bridge,
        quests::run(bridge.clone(), subscribe(bridge), automation.watch_quests()),
    );
    executor.spawn_when_ready(
        bridge,
        boosts::run(bridge.clone(), subscribe(bridge), automation.watch_boosts()),
    );
    let fired = outputs.clone();
    executor.spawn_local(watchdog::run(
        subscribe(bridge),
        automation.watch_scripts(),
        automation.watch_script_run(),
        move |fire| {
            let _ = fired.try_send(Output::Watchdog(fire));
        },
    ));
    executor.spawn_local(player::land_moves(bridge.clone(), subscribe(bridge)));
    let located = outputs.clone();
    executor.spawn_local(world::track_location(
        bridge.clone(),
        bridge.subscribe(world::moves),
        move |location| {
            let _ = located.try_send(Output::Location(location));
        },
    ));
    let world = game_settings::World::new(bridge.clone());
    if let Some(player) = player {
        let settings = game_settings::run(
            world.clone(),
            automation.watch_game_settings(),
            {
                let player = Arc::downgrade(player);
                move || {
                    let player = player.upgrade()?;
                    let rate = player.try_lock().ok()?.frame_rate();
                    Some(rate.round() as u32)
                }
            },
            automation.watch_stage_frame_rate(),
            automation.watch_frame_rate_requests(),
            automation.watch_presentation(),
            {
                let automation = automation.clone();
                move |fps| automation.settle_frame_rate(fps)
            },
        );
        executor.spawn_when_ready(bridge, settings);
    } else {
        executor.spawn_local(game_settings::run_lite(
            world.clone(),
            automation.watch_game_settings(),
            automation.watch_presentation(),
        ));
    }
    executor.spawn_local(run_packet_queue(bridge.clone(), automation.clone()));
    let capture_bridge = bridge.clone();
    let capture = packet_capture::capture(
        bridge.clone(),
        move || capture_bridge.subscribe(packet_capture::wants),
        automation.watch_capture(),
        captured,
    );
    executor.spawn_when_ready(bridge, capture);
    let loading = bridge.subscribe(|event| matches!(event, Event::Progress { .. } | Event::Loaded));
    let loading_bridge = bridge.clone();
    let loading_outputs = outputs.clone();
    executor.spawn_local(async move {
        loop {
            match loading.next().await {
                Ok(Event::Progress { percent }) => {
                    let _ = loading_outputs.try_send(Output::Loading(percent.clamp(0, 100) as u8));
                }
                Ok(_) => break,
                Err(_) if loading_bridge.loaded() => break,
                Err(_) => {}
            }
        }
        let _ = loading_outputs.try_send(Output::Loaded);
    });
    world
}

async fn run_packet_queue(bridge: Session, automation: Automation) {
    bridge.ready().await;
    spammer::run(
        bridge,
        automation.watch_spammer(),
        |status| automation.report_spammer(status),
        || {
            automation.update_spammer(|settings| settings.enabled = false);
        },
    )
    .await
}

fn renderer(
    output: &Rc<surface::Output>,
    viewport: Viewport,
    minimal: bool,
) -> anyhow::Result<Box<dyn RenderBackend>> {
    if minimal {
        Ok(Box::new(Headless::new(viewport.dimensions())))
    } else {
        output.renderer(viewport)
    }
}

async fn run_command(
    bridge: Session,
    automation: Automation,
    cooldown: CombatCooldown,
    command: Command,
) {
    bridge.ready().await;
    let done = match command {
        Command::FetchBoosts(found) => {
            let _ = found.try_send(boosts::fetch(&bridge).await);
            Ok(())
        }
        Command::QuestPickups { after, waiting } => {
            let before = automation.quests();
            let found = drops::newly_taken(&bridge, &automation.drops(), &before, &after).await;
            let _ = waiting.try_send(found);
            Ok(())
        }
        Command::TakeBoosts { picked, missed } => {
            let taken = boosts::take(&bridge, |wants| bridge.subscribe(wants), picked).await;
            let _ = missed.try_send(taken.map(|taken| {
                automation.update_boosts(|state| register_items(&mut state.items, taken.usable));
                taken.missed
            }));
            Ok(())
        }
        Command::JumpChoices {
            here,
            include_cells,
            reply,
        } => {
            tokio::select! {
                biased;
                () = reply.closed() => Ok(()),
                choices = world::jump_choices(&bridge, &here, include_cells) => choices.map(|choices| {
                    let _ = reply.try_send(choices);
                }),
            }
        }
        Command::Jump { cell, pad } => player::jump(&bridge, &cell, Some(&pad), true)
            .await
            .map(drop),
        Command::OpenBank => bank::open(&bridge).await.map(drop),
        Command::SendPacket {
            target,
            packet,
            sent,
        } => {
            let _ = sent.try_send(packets::send(&bridge, target, &packet));
            Ok(())
        }
        Command::ReloadMap(reply) => {
            let _ = reply.try_send(world::reload(&bridge).await);
            Ok(())
        }
        Command::SetSpawnPoint => world::set_spawn_point(&bridge, None, None).await.map(drop),
        Command::Grabber(job) => {
            grabber::run(&bridge, |wants| bridge.subscribe(wants), &cooldown, job).await;
            Ok(())
        }
        Command::Retreat(moved) => {
            let subscribe = |wants| bridge.subscribe(wants);
            tokio::select! {
                biased;
                () = moved.closed() => {}
                result = retreat::retreat(&bridge, &subscribe, automation.scripts().rooms) => {
                    let _ = moved.try_send(result);
                }
            }
            Ok(())
        }
    };
    if let Err(error) = done {
        tracing::warn!(%error, "a game bar command failed");
    }
}

fn stage_fit(player: &mut Player) -> Option<view::StageFit> {
    player.mutate_with_update_context(|context| {
        let stage = context.stage;
        if stage.scale_mode() != StageScaleMode::ShowAll {
            return None;
        }
        let (width, height) = stage.movie_size();
        Some(view::StageFit {
            width: NonZeroU32::new(width)?,
            height: NonZeroU32::new(height)?,
            align: stage.align(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use spammer::SpammerStatus;

    fn enabled_packet_queue() -> Automation {
        let automation = Automation::default();
        automation.update_spammer(|settings| {
            settings.enabled = true;
            settings.packets.push("test".into());
        });
        automation.report_spammer(SpammerStatus::NotInGame);
        automation
    }

    #[tokio::test(start_paused = true)]
    async fn packet_queue_waits_for_the_loader_and_respects_a_stop_while_loading() {
        let automation = enabled_packet_queue();
        let bridge = Session::default();
        let player = PlayerBuilder::new().build();
        bridge.attach(&player);
        let mut queue = std::pin::pin!(run_packet_queue(bridge.clone(), automation.clone()));
        assert!(futures::poll!(&mut queue).is_pending());
        assert_eq!(automation.spammer_status(), SpammerStatus::NotInGame);
        assert!(automation.spammer().enabled);

        automation.update_spammer(|settings| settings.enabled = false);
        bridge.publish_for_test(Event::Loaded);
        assert!(futures::poll!(&mut queue).is_pending());
        assert_eq!(automation.spammer_status(), SpammerStatus::Idle);
        assert!(!automation.spammer().enabled);
    }

    #[tokio::test(start_paused = true)]
    async fn packet_queue_checks_the_target_selected_while_loading() {
        let automation = enabled_packet_queue();
        let bridge = Session::default();
        let mut queue = std::pin::pin!(run_packet_queue(bridge.clone(), automation.clone()));
        assert!(futures::poll!(&mut queue).is_pending());

        automation.update_spammer(|settings| settings.target = PacketTarget::Client);
        bridge.publish_for_test(Event::Loaded);
        assert!(futures::poll!(&mut queue).is_pending());
        assert!(!automation.spammer().enabled);
        assert_eq!(
            automation.spammer_status(),
            SpammerStatus::Failed("packet 1: The client reads %xt% text, JSON or XML".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn packet_queue_cancels_a_pending_start_before_the_next_player_runs() {
        use crate::{
            bridge::Value,
            domain::testing::{FakeLoader, readiness},
        };

        let automation = enabled_packet_queue();
        let (runtime, rx) = Runtime::observed();
        let executor = Executor::new(runtime.inbox.clone());
        let previous = Session::default();
        executor.spawn_local(run_packet_queue(previous.clone(), automation.clone()));
        let Msg::Poll(start) = rx.try_recv().unwrap() else {
            panic!("expected the packet queue task");
        };
        start.run();
        previous.publish_for_test(Event::Loaded);
        executor.cancel(&rx);
        assert!(automation.spammer().enabled);

        let loader = Rc::new(FakeLoader::new(|callback, _| match callback {
            "player.getReadiness" => Ok(readiness(true, true, true)),
            "flash.callGameFunction" => Ok(Value::Null),
            other => panic!("unexpected {other}"),
        }));
        let bridge = Session::with_loader(loader.clone());
        let mut queue = std::pin::pin!(run_packet_queue(bridge, automation.clone()));
        assert!(futures::poll!(&mut queue).is_pending());
        assert_eq!(loader.total_calls(), 2);
        assert_eq!(
            automation.spammer_status(),
            SpammerStatus::Sent { index: 0, count: 1 }
        );
    }

    #[tokio::test]
    async fn zone_packets_follow_the_setting_at_dispatch_even_between_task_polls() {
        use ruffle_core::external::ExternalInterface;

        use crate::{bridge::Value, domain::testing::FakeLoader};

        let automation = Automation::default();
        let bridge = Session::default();
        let loader = Rc::new(FakeLoader::new(|callback, _| {
            assert_eq!(callback, "player.getMap");
            Ok(Value::String("battleon".into()))
        }));
        let (task, before_dispatch) = auto_zone::run(
            loader.clone(),
            subscribe(&bridge),
            automation.watch_auto_zone(),
            auto_zone::random_point,
        );
        let player = PlayerBuilder::new()
            .with_external_interface(Box::new(PlayerEvents {
                bridge,
                before_dispatch,
            }))
            .build();
        let publish = || {
            player.lock().unwrap().mutate_with_update_context(|cx| {
                ExternalInterface::call_method(
                    cx,
                    "onExtensionResponse",
                    &[Value::List(vec![
                        "json".into(),
                        "event".into(),
                        r#"{"type":"json","dataObj":{"cmd":"event","args":{"zoneSet":"A"}}}"#
                            .into(),
                    ])],
                );
            });
        };
        let mut task = std::pin::pin!(task);
        assert!(futures::poll!(&mut task).is_pending());
        automation.update_game_settings(|s| s.auto_zone = true);
        publish();
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(loader.total_calls(), 1);

        publish();
        automation.update_game_settings(|s| s.auto_zone = false);
        publish();
        automation.update_game_settings(|s| s.auto_zone = true);
        publish();
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(loader.total_calls(), 2);
    }

    #[test]
    fn pending_exit_waiters_wake_on_failure_and_shutdown() {
        use std::task::{Context, Wake, Waker};

        struct Waiting(mpsc::Sender<()>);

        impl Wake for Waiting {
            fn wake(self: Arc<Self>) {
                self.0.send(()).unwrap();
            }
        }

        for fail in [false, true] {
            let exit = PlayerExit::default();
            let (send, wake) = mpsc::channel();
            let waker = Waker::from(Arc::new(Waiting(send)));
            let mut cx = Context::from_waker(&waker);
            let mut waiting = std::pin::pin!(exit.wait());
            assert!(waiting.as_mut().poll(&mut cx).is_pending());
            assert!(wake.try_recv().is_err());
            if fail {
                exit.fail("Renderer failed");
            } else {
                exit.shutdown();
            }
            assert_eq!(wake.try_recv(), Ok(()));
            assert!(waiting.poll(&mut cx).is_ready());
        }
    }

    #[test]
    fn player_failure_blocks_cleanup_calls_while_the_player_is_still_alive() {
        use crate::bridge::{Loader, Value};

        struct Cleanup(Session, mpsc::Sender<Result<Value, BridgeError>>);

        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self
                    .1
                    .send(self.0.call("probe.echo", vec!["cleanup".into()]));
            }
        }

        let (_player, bridge) = crate::session::tests::fixture();
        let (session, rx) = Runtime::observed();
        let executor = Executor::new(session.inbox.clone());
        let calls = PlayerCalls {
            exit: &session.exit,
            bridge: &bridge,
            scripts: Calls::new(executor.local.clone(), Automation::default()),
        };
        let start = || {
            let (send, reply) = mpsc::channel();
            let cleanup = Cleanup(bridge.clone(), send);
            executor.spawn_local(async move {
                let _cleanup = cleanup;
                std::future::pending::<()>().await;
            });
            let Msg::Poll(first) = rx.try_recv().unwrap() else {
                panic!("expected the task to start");
            };
            first.run();
            reply
        };
        let healthy = start();
        executor.cancel(&rx);
        assert_eq!(healthy.try_recv().unwrap(), Ok("cleanup".into()));

        let interrupted = start();
        calls.finish(&Err(anyhow::anyhow!("Renderer failed")));
        executor.cancel(&rx);
        assert_eq!(interrupted.try_recv().unwrap(), Err(BridgeError::Stopped));
    }

    #[tokio::test(start_paused = true)]
    async fn player_failure_discards_a_sign_in_wakeup_without_taking_the_next_login_slot() {
        use crate::domain::{auth::LoginGate, testing::FakeLoader};

        static GATE: LoginGate = LoginGate::new();
        let (session, rx) = Runtime::observed();
        let loader = Rc::new(FakeLoader::new(|_, _| Err(BridgeError::Stopped)));
        let settings = auto_relogin::Settings::default();
        let delay = Duration::from_secs(settings.delay_seconds.into());
        let executor = Executor::new(session.inbox.clone());
        let signing_in = executor.local.spawn({
            let loader = loader.clone();
            async move {
                let _ = auto_relogin::recover(
                    &loader,
                    &Logins::gated(&GATE),
                    &Credentials {
                        username: "player".into(),
                        password: String::new(),
                    },
                    None,
                    &settings,
                    auto_relogin::Countdown::starting(delay),
                    |_| {},
                )
                .await;
            }
        });
        let Msg::Poll(first) = rx.try_recv().unwrap() else {
            panic!("expected the sign-in task");
        };
        first.run();
        tokio::time::sleep(delay).await;
        let wakeup = rx.try_recv().expect("the login delay elapsed");
        session.inbox.post(wakeup);
        session.exit.fail("Renderer failed");
        drop(signing_in);
        executor.cancel(&rx);
        assert_eq!(loader.total_calls(), 0);
        assert_eq!(Logins::gated(&GATE).reserve_slot(), Duration::ZERO);
    }

    #[test]
    fn unchanged_layout_sends_no_resize() {
        let (mut runtime, received) = Runtime::observed();
        let first = Viewport::new(500.0, 300.0, 1.0).unwrap();
        let scaled = Viewport::new(250.0, 150.0, 2.0).unwrap();
        let resized = Viewport::new(300.0, 150.0, 2.0).unwrap();
        for viewport in [first, first, scaled, scaled, resized, resized] {
            runtime.resize(viewport);
        }
        let sent: Vec<_> = received
            .try_iter()
            .map(|message| match message {
                Msg::Resize(viewport, None) => viewport,
                _ => panic!("unexpected player message"),
            })
            .collect();
        assert_eq!(sent, [first, scaled, resized]);
    }

    #[test]
    fn prepare_frame_always_requests_a_frame_even_when_viewport_is_unchanged() {
        let (mut runtime, received) = Runtime::observed();
        let viewport = Viewport::new(500.0, 300.0, 2.0).unwrap();
        runtime.resize(viewport);
        let _first = runtime.prepare_frame(viewport);
        let _second = runtime.prepare_frame(viewport);
        let requests: Vec<_> = received
            .try_iter()
            .map(|message| match message {
                Msg::Resize(v, req) => (v, req.is_some()),
                _ => panic!("unexpected player message"),
            })
            .collect();
        assert_eq!(
            requests,
            [(viewport, false), (viewport, true), (viewport, true)]
        );
    }

    #[test]
    fn display_frames_coalesce_while_input_still_arrives() {
        let (messages, received) = mpsc::channel();
        let inbox = Inbox {
            messages,
            shown_at: Arc::default(),
        };
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let inbox = &inbox;
                scope.spawn(move || {
                    for _ in 0..1000 {
                        inbox.request_frame(Instant::now());
                    }
                });
            }
        });
        let latest = Instant::now();
        inbox.request_frame(latest);
        inbox.post(Msg::View(ViewEvent::Focus(false)));
        assert!(matches!(received.try_recv(), Ok(Msg::Frame)));
        assert_eq!(inbox.shown_at.lock().unwrap().take(), Some(latest));
        assert!(matches!(
            received.try_recv(),
            Ok(Msg::View(ViewEvent::Focus(false)))
        ));
        assert!(matches!(
            received.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }
}
