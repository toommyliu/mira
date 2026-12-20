mod backends;
pub(crate) mod context_menu;
mod executor;
pub(crate) mod extras;
pub(crate) mod net;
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
        sign_in::{self, SignInStatus},
        spammer, watchdog,
    },
    bridge::{self, Bridge, BridgeError, Event, Packets},
    domain::{
        CombatCooldown,
        auth::{Credentials, LOGIN_GATE, Logins},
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
    scripting::{self, Calls, GameSession, ToPlayer},
};
use backends::{Headless, Navigator, Storage, Ui};
use context_menu::{ContextMenu, MenuSelection, OpenMenu, PlayerInput};
use executor::{Executor, Tasks, schedule, spawn};
pub(crate) use surface::Surface;
use view::{Effect, ViewEvent, Viewport};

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
    Relog,
    Wake,
    Stop,
}

pub(crate) enum Output {
    Menu(ContextMenu),
    AutoRelogin(auto_relogin::Report),
    FrameClock(bool),
    Cursor(MouseCursor),
    FullScreen(bool),
    Loading(u8),
    Loaded,
    Location(Option<world::Arrival>),
    SignIn(SignInStatus),
    Stage(Option<view::StageFit>),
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
    ReloadMap,
    SetSpawnPoint,
    FetchBoosts(async_channel::Sender<Result<Vec<boosts::Owned>, BridgeError>>),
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
    bridge: &'a Bridge,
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
    pub(crate) storage: shared_objects::PlayerStorage,
    pub(crate) device: reqwest::header::HeaderValue,
    pub(crate) exited: tokio::sync::oneshot::Sender<anyhow::Result<Shutdown>>,
    pub(crate) outputs: async_channel::Sender<Output>,
    pub(crate) captured: PacketOutbox,
    pub(crate) stats: tokio::sync::watch::Sender<Option<stats::Report>>,
    pub(crate) automation: Automation,
    pub(crate) extras: tokio::sync::watch::Receiver<crate::settings::Extras>,
    pub(crate) profiles: tokio::sync::watch::Receiver<Arc<ProfileLibrary>>,
    pub(crate) armies: Armies,
    pub(crate) roster: Viewer,
    pub(crate) span: tracing::Span,
}

pub(crate) struct Runtime {
    inbox: Inbox,
    pub(crate) exit: PlayerExit,
    running: Option<tokio::sync::watch::Sender<()>>,
    writes: shared_objects::SaveOrder,
    viewport: Option<Viewport>,
}

impl Runtime {
    pub(crate) fn spawn(launch: PlayerLaunch) -> std::io::Result<(Self, crate::worker::Worker)> {
        let (tx, rx) = mpsc::channel();
        let inbox = Inbox {
            messages: tx,
            shown_at: Arc::default(),
        };
        let outbox = inbox.clone();
        let exit = PlayerExit::default();
        let worker_exit = exit.clone();
        let (running, active) = tokio::sync::watch::channel(());
        let writes = launch.storage.writes.clone();
        let saving = writes.clone();
        let worker = crate::worker::Worker::spawn("mira-player", move || {
            let _session = launch.span.entered();
            let result = match futures::executor::block_on(launch.storage.open(active)) {
                Ok(None) => Ok(Shutdown),
                Err(error) => Err(error.into()),
                Ok(Some(storage)) => run(PlayerLoop {
                    preferences: launch.preferences,
                    storage: Storage::new(storage, saving),
                    device: launch.device,
                    rx: &rx,
                    exit: &worker_exit,
                    inbox: outbox,
                    outputs: launch.outputs,
                    captured: launch.captured,
                    stats: launch.stats,
                    automation: launch.automation,
                    extras: launch.extras,
                    profiles: launch.profiles,
                    armies: launch.armies,
                    roster: launch.roster,
                }),
            };
            if let Err(error) = &result {
                worker_exit.fail(error);
                tracing::error!(%error, "player failed");
            }
            let _ = launch.exited.send(result);
        })?;
        Ok((
            Self {
                inbox,
                exit,
                running: Some(running),
                writes,
                viewport: None,
            },
            worker,
        ))
    }

    pub(crate) fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            self.exit.shutdown();
            self.writes.close();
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
        if !self.closing() {
            self.inbox.post(Msg::Command(command));
        }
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
            bridge: &Bridge::default(),
            scripts: Calls::new(
                Arc::new(|task| {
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

    pub(crate) fn observed() -> (Self, mpsc::Receiver<Msg>) {
        let (messages, received) = mpsc::channel();
        let runtime = Self {
            exit: PlayerExit::default(),
            inbox: Inbox {
                messages,
                shown_at: Arc::default(),
            },
            running: Some(tokio::sync::watch::channel(()).0),
            writes: Default::default(),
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

struct PlayerLoop<'a> {
    preferences: crate::settings::Player,
    storage: Storage,
    device: reqwest::header::HeaderValue,
    rx: &'a mpsc::Receiver<Msg>,
    exit: &'a PlayerExit,
    inbox: Inbox,
    outputs: async_channel::Sender<Output>,
    captured: PacketOutbox,
    stats: tokio::sync::watch::Sender<Option<stats::Report>>,
    automation: Automation,
    extras: tokio::sync::watch::Receiver<crate::settings::Extras>,
    profiles: tokio::sync::watch::Receiver<Arc<ProfileLibrary>>,
    armies: Armies,
    roster: Viewer,
}

fn run(player_loop: PlayerLoop<'_>) -> anyhow::Result<Shutdown> {
    let PlayerLoop {
        preferences,
        storage,
        device,
        rx,
        exit,
        inbox,
        outputs,
        captured,
        stats,
        automation,
        extras,
        profiles,
        armies,
        roster,
    } = player_loop;
    let mut pacing = pacing::Pacing::new(Instant::now());
    let mut early = Vec::new();
    let mut full_screen = false;
    let (mut viewport, mut frames) = loop {
        match rx.recv()? {
            Msg::Resize(viewport, presented) => break (viewport, presented),
            Msg::View(ViewEvent::Visible(visible)) => pacing.visible = visible,
            Msg::View(ViewEvent::Throttle(throttle)) => {
                pacing.set_throttle(throttle, Instant::now())
            }
            Msg::Stop => return Ok(Shutdown),
            Msg::FullScreen(full) => full_screen = full,
            message @ Msg::SignIn { .. } => early.push(message),
            _ => {}
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _timers = runtime.enter();
    let net = net::Net::new(runtime.handle().clone(), device)?;
    let executor = Executor::new(inbox.clone());
    let movie = SwfMovie::from_data(
        include_bytes!("../../assets/loader.swf"),
        "file:///mira/loader.swf".into(),
        None,
        None,
    )?;
    let bridge = Bridge::default();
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
    pacing.minimal = automation.minimal_rendering();
    let output = Rc::new(surface::Output::default());
    let player = PlayerBuilder::new()
        .with_boxed_renderer(renderer(&output, viewport, pacing.minimal)?)
        .with_navigator(Navigator::new(net, executor.clone(), outputs.clone()))
        .with_boxed_audio(Box::new(backends::audio::audio()))
        .with_external_interface(Box::new(PlayerEvents {
            bridge: bridge.clone(),
            before_dispatch: move || {
                refresh_afk();
                refresh_zones();
            },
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
    let session = Rc::new(GameSession {
        bridge: bridge.clone(),
        logins: Rc::new(Logins::gated(&LOGIN_GATE)),
        armies,
        roster,
        counter_attacks: CounterAttacks::new(bridge.subscribe_unbounded(counter_attack::wants)),
        cooldown: CombatCooldown::default(),
        profiles,
    });
    executor.spawn_local(anti_afk);
    executor.spawn_local(auto_zone);
    let listeners = extras::Listeners::new(bridge.clone());
    executor.spawn_local(
        listeners
            .clone()
            .run(bridge.subscribe(extras::wants), extras),
    );
    let (statuses, world) = install_background_tasks(
        &executor,
        &player,
        &session,
        &automation,
        &outputs,
        captured,
    );
    player
        .lock()
        .unwrap()
        .set_frame_interpolation(preferences.smooth_motion);
    let mut open_menu: Option<OpenMenu> = None;
    let mut calls = PlayerCalls {
        exit,
        bridge: &bridge,
        scripts: Calls::new(Arc::new(schedule(&inbox)), automation.clone()),
    };
    let mut input = PlayerInput::new(bridge.clone());
    let mut stats = stats::Collector::new(stats, preferences.performance_stats);
    let mut last_tick = Instant::now();
    let mut frame_clock_enabled = false;
    let mut stage = None;
    pacing.shown = frames.is_some();
    pacing.resized = pacing.shown;
    let mut retrying = false;
    let mut wait = Duration::ZERO;
    let mut effects = Vec::new();
    for message in early {
        inbox.post(message);
    }
    let mut signing_in = None;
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
            match message {
                Some(Msg::Stop) => break 'running Ok(Shutdown),
                Some(Msg::Poll(task)) => {
                    task.run();
                }
                Some(Msg::Script(message)) => calls.scripts.handle(message, |call, state| {
                    scripting::answer(session.clone(), state, call)
                }),
                Some(Msg::SignIn {
                    credentials,
                    server,
                }) => {
                    let bridge = bridge.clone();
                    let attempt = sign_in::run(
                        bridge.clone(),
                        session.logins.clone(),
                        credentials,
                        server,
                        automation.auto_relogin(),
                        statuses.clone(),
                    );
                    drop(signing_in.replace(spawn(&inbox, async move {
                        bridge.ready().await;
                        attempt.await
                    })));
                }
                Some(Msg::Relog) => match session.logins.last() {
                    Some(last) => {
                        if let Err(error) = bridge::auth::logout(&bridge) {
                            tracing::warn!(%error, "couldn't log out to relog");
                        }
                        inbox.post(Msg::SignIn {
                            credentials: last.credentials,
                            server: Some(last.server),
                        });
                    }
                    None => tracing::warn!("couldn't relog without a captured login"),
                },
                Some(Msg::Command(command)) => executor.spawn_local(run_command(
                    bridge.clone(),
                    automation.clone(),
                    session.cooldown.clone(),
                    command,
                )),
                Some(Msg::FullScreen(full)) => Ui::follow_window(&mut player.lock().unwrap(), full),
                Some(Msg::Hide) => {
                    pacing.shown = false;
                    frames = None;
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
                    let mut player = player.lock().unwrap();
                    view::translate(event, viewport, &mut effects);
                    for effect in effects.drain(..) {
                        match effect {
                            Effect::Event(event) => {
                                if let Some(menu) = input.handle_event(&mut player, event) {
                                    let context_menu = ContextMenu {
                                        items: menu.items.clone(),
                                        at: menu.position(viewport),
                                        smooth_motion: player.frame_interpolation(),
                                        stats: stats.enabled,
                                    };
                                    if outputs.try_send(Output::Menu(context_menu)).is_ok() {
                                        open_menu = Some(menu);
                                    } else {
                                        menu.close(&mut player, None);
                                    }
                                }
                            }
                            Effect::MouseInStage(inside) => player.set_mouse_in_stage(inside),
                            Effect::Visible(visible) => pacing.visible = visible,
                            Effect::Throttle(throttle) => {
                                pacing.set_throttle(throttle, Instant::now())
                            }
                        }
                    }
                }
                Some(Msg::ReleaseKeys) => input.release_keys(&mut player.lock().unwrap()),
                Some(Msg::MenuClosed(selection)) => {
                    if let Some(menu) = open_menu.take() {
                        let mut player = player.lock().unwrap();
                        menu.close(&mut player, selection);
                        if matches!(selection, Some(MenuSelection::Stats)) {
                            stats.enabled = !stats.enabled;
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
            if viewport != next {
                let mut player = player.lock().unwrap();
                player.set_viewport_dimensions(next.dimensions());
                viewport = next;
            }
        }
        if minimal != pacing.minimal {
            let next = match renderer(&output, viewport, minimal) {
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
        let force_full_render = pacing.resized;
        if let Some(stream) = &frames
            && !stream.is_closed()
            && output.has_capacity()
            && pacing.draw(
                now,
                player.needs_render(),
                interpolating,
                frame_shown_at.is_some(),
            )
        {
            let fit = stage_fit(&mut player);
            if fit != stage && outputs.try_send(Output::Stage(fit)).is_ok() {
                stage = fit;
            }
            if output.render(&mut player, stream, force_full_render) {
                retrying = false;
            } else if retrying {
                frames = None;
                pacing.shown = false;
            } else {
                retrying = true;
                pacing.resized = true;
            }
        }
        stats.sample(&mut player, viewport.dimensions());
        wait = player.time_til_next_frame();
    };
    calls.finish(&result);
    cancel_player_tasks(signing_in, &executor.tasks, rx);
    result
}

struct PlayerEvents<F> {
    bridge: Bridge,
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
    bridge: &Bridge,
) -> impl Fn(F) -> bridge::Subscription + 'static {
    let bridge = bridge.clone();
    move |wants| bridge.subscribe(wants)
}

fn install_background_tasks(
    executor: &Executor,
    player: &Arc<Mutex<Player>>,
    session: &GameSession,
    automation: &Automation,
    outputs: &async_channel::Sender<Output>,
    captured: PacketOutbox,
) -> (Rc<sign_in::Statuses>, Rc<game_settings::World<Bridge>>) {
    let GameSession {
        bridge,
        logins,
        counter_attacks,
        cooldown,
        profiles,
        ..
    } = session;
    let phases = outputs.clone();
    executor.spawn_local(
        cooldown
            .clone()
            .track(bridge.clone(), bridge.subscribe(CombatCooldown::wants)),
    );
    executor.spawn_local(anti_counter::run(
        bridge.clone(),
        automation.watch_game_settings(),
        counter_attacks.clone(),
    ));
    executor.spawn_local(auto_relogin::run(
        bridge.clone(),
        logins.clone(),
        bridge.subscribe(auto_relogin::wants),
        automation.watch_auto_relogin(),
        move |phase| {
            let _ = phases.try_send(Output::AutoRelogin(phase));
        },
    ));
    let reported = outputs.clone();
    let online = automation.clone();
    let statuses = Rc::new(sign_in::Statuses::new(move |status| {
        online.set_online(matches!(status, SignInStatus::Online { .. }));
        let _ = reported.try_send(Output::SignIn(status));
    }));
    let watched = bridge.clone();
    let watch = sign_in::watch(
        bridge.clone(),
        logins.clone(),
        bridge.subscribe(auto_relogin::wants),
        statuses.clone(),
    );
    executor.spawn_local(async move {
        watched.ready().await;
        watch.await
    });
    executor.spawn_local(server_clock::watch(
        Packets::subscribe(|wants| bridge.subscribe(wants)),
        chrono::Utc::now,
    ));
    executor.spawn_local(auto_attack::run(
        bridge.clone(),
        automation.watch_auto_attack(),
        counter_attacks.clone(),
        subscribe(bridge),
        profiles.clone(),
    ));
    executor.spawn_local(quests::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_quests(),
    ));
    let beeps = outputs.clone();
    executor.spawn_local(drops::run(
        bridge.clone(),
        subscribe(bridge),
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
    ));
    executor.spawn_local(boosts::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_boosts(),
    ));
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
    executor.spawn_local(game_settings::run(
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
    ));
    let spammer_reports = automation.clone();
    let spammer_stops = automation.clone();
    executor.spawn_local(spammer::run(
        bridge.clone(),
        automation.watch_spammer(),
        move |status| spammer_reports.report_spammer(status),
        move || {
            spammer_stops.update_spammer(|settings| settings.enabled = false);
        },
    ));
    let capture_bridge = bridge.clone();
    let capture = packet_capture::capture(
        bridge.clone(),
        move || capture_bridge.subscribe(packet_capture::wants),
        automation.watch_capture(),
        captured,
    );
    let capture_ready = bridge.clone();
    executor.spawn_local(async move {
        capture_ready.ready().await;
        capture.await
    });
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
    (statuses, world)
}

fn cancel_player_tasks(
    signing_in: Option<async_task::Task<()>>,
    tasks: &Tasks,
    rx: &mpsc::Receiver<Msg>,
) {
    drop(signing_in);
    tasks.borrow_mut().clear();
    // Cancellation queues a final wake. Drop local futures on the player
    // thread without polling any other work that was already ready.
    rx.try_iter().for_each(drop);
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
    bridge: Bridge,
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
        Command::ReloadMap => world::reload(&bridge).await.map(drop),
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

    #[tokio::test]
    async fn zone_packets_follow_the_setting_at_dispatch_even_between_task_polls() {
        use ruffle_core::external::ExternalInterface;

        use crate::{bridge::Value, domain::testing::FakeLoader};

        let automation = Automation::default();
        let bridge = Bridge::default();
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

        struct Cleanup(Bridge, mpsc::Sender<Result<Value, BridgeError>>);

        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self
                    .1
                    .send(self.0.call("probe.echo", vec!["cleanup".into()]));
            }
        }

        let (_player, bridge) = bridge::tests::fixture();
        let (session, rx) = Runtime::observed();
        let executor = Executor::new(session.inbox.clone());
        let calls = PlayerCalls {
            exit: &session.exit,
            bridge: &bridge,
            scripts: Calls::new(Arc::new(schedule(&session.inbox)), Automation::default()),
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
        cancel_player_tasks(None, &executor.tasks, &rx);
        assert_eq!(healthy.try_recv().unwrap(), Ok("cleanup".into()));

        let interrupted = start();
        calls.finish(&Err(anyhow::anyhow!("Renderer failed")));
        cancel_player_tasks(None, &executor.tasks, &rx);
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
        let signing_in = spawn(&session.inbox, {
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
        cancel_player_tasks(Some(signing_in), &Tasks::default(), &rx);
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
