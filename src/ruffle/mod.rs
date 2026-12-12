mod backends;
pub(crate) mod context_menu;
pub(crate) mod extras;
mod net;
mod pacing;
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
    config::Letterbox, tag_utils::SwfMovie,
};
use ruffle_render::backend::RenderBackend;

use crate::{
    army::Armies,
    automation::{
        anti_afk, anti_counter, auto_attack, auto_relogin, auto_zone, boosts, drops, game_settings,
        packets as packet_capture, quests, register_items, settings::Automation, sign_in, spammer,
        watchdog,
    },
    bridge::{self, Bridge, CallError, Event, Packets},
    domain::{
        CombatCooldown,
        auth::{Credentials, LOGIN_GATE, Logins},
        bank,
        counter_attack::{self, CounterAttacks},
        grabber, packets, player,
        profiles::Library,
        retreat, server_clock,
        world::{self, Location},
    },
    roster::Viewer,
    scripting::{self, Calls, ToPlayer},
};
use backends::{Headless, Navigator, Storage, Tasks, Ui, schedule, spawn, spawn_local};
use context_menu::{ContextMenu, MenuSelection, OpenMenu, PlayerInput};
pub(crate) use surface::{FrameRequest, FrameWaiter, PlayerLayer, PreparedDrawable, Surface};
use view::{Effect, ViewEvent, Viewport};

pub(crate) enum Msg {
    Resize(Viewport, Option<FrameRequest>),
    View(ViewEvent),
    MenuClosed(Option<MenuSelection>),
    ReleaseKeys,
    Frame,
    Poll(async_task::Runnable),
    LoadFailed(String),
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
    SignIn(sign_in::Status),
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
        target: packets::Target,
        packet: String,
        sent: async_channel::Sender<Result<packets::Delivery, CallError>>,
    },
    OpenBank,
    ReloadMap,
    SetSpawnPoint,
    FetchBoosts(async_channel::Sender<Result<Vec<boosts::Owned>, CallError>>),
    TakeBoosts {
        picked: Vec<boosts::Owned>,
        missed: async_channel::Sender<Result<Vec<String>, CallError>>,
    },
    QuestPickups {
        after: quests::State,
        waiting: async_channel::Sender<Result<Vec<drops::Waiting>, CallError>>,
    },
    Grabber(grabber::Job),
    Retreat(async_channel::Sender<Result<bool, CallError>>),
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
pub(crate) struct PlayerExit(Arc<OnceLock<Result<Shutdown, String>>>);

impl PlayerExit {
    pub(crate) fn fail(&self, reason: impl ToString) {
        self.0.get_or_init(|| Err(reason.to_string()));
    }

    fn shutdown(&self) {
        let _ = self.0.set(Ok(Shutdown));
    }

    pub(crate) fn stopped(&self) -> bool {
        self.0.get().is_some()
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.0.get()?.as_ref().err().map(String::as_str)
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

pub(crate) struct Runtime {
    inbox: Inbox,
    pub(crate) exit: PlayerExit,
    running: Option<tokio::sync::watch::Sender<()>>,
    writes: crate::shared_objects::SaveOrder,
    viewport: Option<Viewport>,
}

impl Runtime {
    pub(crate) fn spawn(
        surface: Surface,
        preferences: crate::settings::Player,
        storage: crate::shared_objects::PlayerStorage,
        device: reqwest::header::HeaderValue,
        exited: tokio::sync::oneshot::Sender<anyhow::Result<Shutdown>>,
        outputs: async_channel::Sender<Output>,
        captured: packet_capture::Outbox,
        stats: tokio::sync::watch::Sender<Option<stats::Report>>,
        automation: Automation,
        extras: tokio::sync::watch::Receiver<extras::Extras>,
        profiles: tokio::sync::watch::Receiver<Arc<Library>>,
        armies: Armies,
        roster: Viewer,
        span: tracing::Span,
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
        let writes = storage.writes.clone();
        let saving = writes.clone();
        let worker = crate::worker::Worker::spawn("mira-player", move || {
            let _session = span.entered();
            let result = match futures::executor::block_on(storage.open(active)) {
                Ok(None) => Ok(Shutdown),
                Err(error) => Err(error.into()),
                Ok(Some(storage)) => run(
                    surface,
                    preferences,
                    Storage::new(storage, saving),
                    device,
                    &rx,
                    &worker_exit,
                    outbox,
                    outputs,
                    captured,
                    stats,
                    automation,
                    extras,
                    profiles,
                    armies,
                    roster,
                ),
            };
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

    pub(crate) fn prepare_frame(&mut self, viewport: Viewport) -> FrameWaiter {
        let (request, waiter) = surface::frame_channel();
        self.viewport = Some(viewport);
        self.inbox.post(Msg::Resize(viewport, Some(request)));
        waiter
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

fn run(
    surface: Surface,
    preferences: crate::settings::Player,
    storage: Storage,
    device: reqwest::header::HeaderValue,
    rx: &mpsc::Receiver<Msg>,
    exit: &PlayerExit,
    inbox: Inbox,
    outputs: async_channel::Sender<Output>,
    captured: packet_capture::Outbox,
    stats: tokio::sync::watch::Sender<Option<stats::Report>>,
    automation: Automation,
    extras: tokio::sync::watch::Receiver<extras::Extras>,
    profiles: tokio::sync::watch::Receiver<Arc<Library>>,
    armies: Armies,
    roster: Viewer,
) -> anyhow::Result<Shutdown> {
    let mut pacing = pacing::Pacing::new(Instant::now());
    let mut early = Vec::new();
    let mut full_screen = false;
    let (mut viewport, first_frame) = loop {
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
    let tasks = Tasks::default();
    let movie = SwfMovie::from_data(
        include_bytes!("../../assets/loader.swf"),
        "file:///mira/loader.swf".into(),
        None,
        None,
    )?;
    let bridge = Bridge::default();
    pacing.minimal = automation.minimal_rendering();
    let player = PlayerBuilder::new()
        .with_boxed_renderer(renderer(&surface, pacing.minimal, viewport)?)
        .with_navigator(Navigator::new(
            net,
            bridge.clone(),
            inbox.clone(),
            tasks.clone(),
            outputs.clone(),
        ))
        .with_boxed_audio(Box::new(backends::audio::audio()))
        .with_external_interface(Box::new(bridge.clone()))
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
    let phases = outputs.clone();
    let logins = Rc::new(Logins::gated(&LOGIN_GATE));
    let counter_attacks = CounterAttacks::default();
    let cooldown = CombatCooldown::default();
    spawn_local(
        &inbox,
        &tasks,
        cooldown
            .clone()
            .track(bridge.clone(), bridge.subscribe(CombatCooldown::wants)),
    );
    spawn_local(
        &inbox,
        &tasks,
        anti_counter::run(
            bridge.clone(),
            bridge.subscribe(counter_attack::wants),
            automation.watch_game_settings(),
            counter_attacks.clone(),
        ),
    );
    spawn_local(
        &inbox,
        &tasks,
        anti_afk::run(
            bridge.clone(),
            bridge.subscribe(anti_afk::wants),
            automation.watch_game_settings(),
        ),
    );
    spawn_local(
        &inbox,
        &tasks,
        auto_relogin::run(
            bridge.clone(),
            logins.clone(),
            bridge.subscribe(auto_relogin::wants),
            automation.watch_auto_relogin(),
            move |phase| {
                let _ = phases.try_send(Output::AutoRelogin(phase));
            },
        ),
    );
    let reported = outputs.clone();
    let session = automation.clone();
    let statuses = Rc::new(sign_in::Statuses::new(move |status| {
        session.set_online(matches!(status, sign_in::Status::Online { .. }));
        let _ = reported.try_send(Output::SignIn(status));
    }));
    let watched = bridge.clone();
    let watch = sign_in::watch(
        bridge.clone(),
        logins.clone(),
        bridge.subscribe(auto_relogin::wants),
        statuses.clone(),
    );
    spawn_local(&inbox, &tasks, async move {
        if watched.ready().await.is_ok() {
            watch.await
        }
    });
    spawn_local(
        &inbox,
        &tasks,
        server_clock::watch(
            Packets::subscribe(|wants| bridge.subscribe(wants)),
            chrono::Utc::now,
        ),
    );
    spawn_local(
        &inbox,
        &tasks,
        auto_zone::run(
            bridge.clone(),
            Packets::subscribe(|wants| bridge.subscribe(wants)),
            automation.watch_game_settings(),
            auto_zone::random_point,
        ),
    );
    let subscriber = bridge.clone();
    spawn_local(
        &inbox,
        &tasks,
        auto_attack::run(
            bridge.clone(),
            automation.watch_auto_attack(),
            counter_attacks.clone(),
            move |wants| subscriber.subscribe(wants),
            profiles.clone(),
        ),
    );
    let subscriber = bridge.clone();
    spawn_local(
        &inbox,
        &tasks,
        quests::run(
            bridge.clone(),
            move |wants| subscriber.subscribe(wants),
            automation.watch_quests(),
        ),
    );
    let subscriber = bridge.clone();
    let beeps = outputs.clone();
    spawn_local(
        &inbox,
        &tasks,
        drops::run(
            bridge.clone(),
            move |wants| subscriber.subscribe(wants),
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
        ),
    );
    let subscriber = bridge.clone();
    spawn_local(
        &inbox,
        &tasks,
        boosts::run(
            bridge.clone(),
            move |wants| subscriber.subscribe(wants),
            automation.watch_boosts(),
        ),
    );
    let subscriber = bridge.clone();
    let fired = outputs.clone();
    spawn_local(
        &inbox,
        &tasks,
        watchdog::run(
            move |wants| subscriber.subscribe(wants),
            automation.watch_scripts(),
            automation.watch_script_run(),
            move |fire| {
                let _ = fired.try_send(Output::Watchdog(fire));
            },
        ),
    );
    let subscriber = bridge.clone();
    spawn_local(
        &inbox,
        &tasks,
        player::land_moves(bridge.clone(), move |wants| subscriber.subscribe(wants)),
    );
    let located = outputs.clone();
    spawn_local(
        &inbox,
        &tasks,
        world::track_location(
            bridge.clone(),
            bridge.subscribe(world::moves),
            move |location| {
                let _ = located.try_send(Output::Location(location));
            },
        ),
    );
    spawn_local(
        &inbox,
        &tasks,
        game_settings::run(
            bridge.clone(),
            automation.watch_game_settings(),
            {
                let player = Arc::downgrade(&player);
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
        ),
    );
    spawn_local(
        &inbox,
        &tasks,
        extras::run(bridge.clone(), bridge.subscribe(extras::wants), extras),
    );
    let spammer_reports = automation.clone();
    let spammer_stops = automation.clone();
    spawn_local(
        &inbox,
        &tasks,
        spammer::run(
            bridge.clone(),
            automation.watch_spammer(),
            move |status| spammer_reports.report_spammer(status),
            move || {
                spammer_stops.update_spammer(|settings| settings.enabled = false);
            },
        ),
    );
    let capture_bridge = bridge.clone();
    let capture = packet_capture::capture(
        bridge.clone(),
        move || capture_bridge.subscribe(packet_capture::wants),
        automation.watch_capture(),
        captured,
    );
    let capture_ready = bridge.clone();
    spawn_local(&inbox, &tasks, async move {
        if capture_ready.ready().await.is_ok() {
            capture.await
        }
    });
    let loading = bridge.subscribe(|event| matches!(event, Event::Progress { .. }));
    let loading_bridge = bridge.clone();
    let loading_outputs = outputs.clone();
    let loading_inbox = inbox.clone();
    spawn_local(&inbox, &tasks, async move {
        let mut ready = std::pin::pin!(loading_bridge.ready());
        let result = loop {
            tokio::select! {
                biased;
                result = &mut ready => break result,
                event = loading.next() => {
                    if let Ok(Event::Progress { percent }) = event {
                        let _ = loading_outputs.try_send(Output::Loading(percent.clamp(0, 100) as u8));
                    }
                }
            }
        };
        match result {
            Ok(()) => {
                let _ = loading_outputs.try_send(Output::Loaded);
            }
            Err(reason) => loading_inbox.post(Msg::LoadFailed(reason)),
        }
    });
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
    let mut applied_viewport = viewport;
    let mut waiting_for_frame = first_frame;
    pacing.resized = waiting_for_frame.is_some();
    let mut wait = Duration::ZERO;
    let mut effects = Vec::new();
    for message in early {
        inbox.post(message);
    }
    let mut signing_in = None;
    let result = 'running: loop {
        let mut frame_shown_at = None;
        let mut resized_request: Option<Option<FrameRequest>> = None;
        let mut viewport_changed = false;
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
                Some(Msg::LoadFailed(reason)) => break 'running Err(anyhow::Error::msg(reason)),
                Some(Msg::Poll(task)) => {
                    task.run();
                }
                Some(Msg::Script(message)) => calls.scripts.handle(message, |call, state| {
                    scripting::answer(
                        bridge.clone(),
                        logins.clone(),
                        armies.clone(),
                        roster.clone(),
                        counter_attacks.clone(),
                        cooldown.clone(),
                        profiles.clone(),
                        state,
                        call,
                    )
                }),
                Some(Msg::SignIn {
                    credentials,
                    server,
                }) => {
                    let bridge = bridge.clone();
                    let attempt = sign_in::run(
                        bridge.clone(),
                        logins.clone(),
                        credentials,
                        server,
                        automation.auto_relogin(),
                        statuses.clone(),
                    );
                    drop(signing_in.replace(spawn(&inbox, async move {
                        if bridge.ready().await.is_ok() {
                            attempt.await
                        }
                    })));
                }
                Some(Msg::Relog) => match logins.last() {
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
                Some(Msg::Command(command)) => spawn_local(
                    &inbox,
                    &tasks,
                    run_command(
                        bridge.clone(),
                        automation.clone(),
                        cooldown.clone(),
                        command,
                    ),
                ),
                Some(Msg::FullScreen(full)) => Ui::follow_window(&mut player.lock().unwrap(), full),
                Some(Msg::Resize(next, request)) => {
                    let same = next == viewport;
                    viewport = next;
                    match (&mut resized_request, request) {
                        (Some(existing), None) if same && existing.is_some() => {}
                        (_, request) => resized_request = Some(request),
                    }
                }
                Some(Msg::Frame) => frame_shown_at = inbox.shown_at.lock().unwrap().take(),
                Some(Msg::View(event))
                    if open_menu.is_some()
                        && !matches!(
                            event,
                            ViewEvent::Focus(_) | ViewEvent::Visible(_) | ViewEvent::Throttle(_)
                        ) => {}
                Some(Msg::View(event)) => {
                    let needs_matrix = matches!(
                        event,
                        ViewEvent::MouseMove(_)
                            | ViewEvent::MouseDown { .. }
                            | ViewEvent::MouseUp { .. }
                    );
                    let mut player = player.lock().unwrap();
                    if needs_matrix && viewport != applied_viewport {
                        player.set_viewport_dimensions(viewport.dimensions());
                        applied_viewport = viewport;
                        viewport_changed = true;
                    }
                    view::translate(event, viewport, &mut effects);
                    for effect in effects.drain(..) {
                        match effect {
                            Effect::Event(event) => {
                                if let Some(menu) = input.handle_event(&mut player, event) {
                                    let context_menu = ContextMenu {
                                        items: menu.items.clone(),
                                        at: menu.position(viewport),
                                        smooth_motion: player.frame_interpolation(),
                                        stats: stats.enabled(),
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
                            stats.configure(&mut player, !stats.enabled(), pacing.minimal);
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
        let minimal = automation.minimal_rendering();
        if minimal != pacing.minimal {
            let next = match renderer(&surface, minimal, applied_viewport) {
                Ok(next) => next,
                Err(error) => break Err(error),
            };
            drop(player.lock().unwrap().replace_renderer(next));
            pacing.minimal = minimal;
            if !minimal {
                let _ = bridge::flash::call_game_function0(&bridge, "world.applySmoothBG");
            }
        }
        let mut player = player.lock().unwrap();
        if let Some(request) = resized_request {
            let resized = viewport != applied_viewport;
            if resized {
                player.set_viewport_dimensions(viewport.dimensions());
                applied_viewport = viewport;
                viewport_changed = true;
            }
            if viewport_changed || request.is_some() {
                waiting_for_frame = request;
                pacing.resized = true;
            }
        }
        stats.configure(&mut player, stats.enabled(), pacing.minimal);
        if !pacing.minimal
            && pacing.visible
            && let Some(request) = waiting_for_frame
                .take()
                .filter(|request| !request.is_cancelled())
        {
            if let Some(prepared) = surface.capture_frame(applied_viewport, || player.render()) {
                pacing.resized = false;
                let fit = stage_fit(&mut player);
                if fit != stage && outputs.try_send(Output::Stage(fit)).is_ok() {
                    stage = fit;
                }
                request.complete(prepared);
            } else {
                waiting_for_frame = Some(request);
                pacing.resized = true;
            }
        }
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
        if waiting_for_frame.is_none()
            && surface.can_present_async(applied_viewport)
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
            if !surface.render_frame(applied_viewport, || player.render()) {
                pacing.resized = true;
            }
        }
        stats.sample(&mut player, applied_viewport.dimensions());
        wait = player.time_til_next_frame();
        if !pacing.minimal && pacing.visible && waiting_for_frame.is_some() {
            wait = wait.min(Duration::from_millis(8));
        }
    };
    calls.finish(&result);
    cancel_player_tasks(signing_in, &tasks, rx);
    result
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
    surface: &Surface,
    minimal: bool,
    viewport: Viewport,
) -> anyhow::Result<Box<dyn RenderBackend>> {
    if minimal {
        Ok(Box::new(Headless::new(viewport.dimensions())))
    } else {
        surface.renderer(viewport)
    }
}

async fn run_command(
    bridge: Bridge,
    automation: Automation,
    cooldown: CombatCooldown,
    command: Command,
) {
    if bridge.ready().await.is_err() {
        return;
    }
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

    #[test]
    fn player_failure_blocks_cleanup_calls_while_the_player_is_still_alive() {
        use crate::bridge::{Loader, Value};

        struct Cleanup(Bridge, mpsc::Sender<Result<Value, CallError>>);

        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self
                    .1
                    .send(self.0.call("probe.echo", vec!["cleanup".into()]));
            }
        }

        let (_player, bridge) = bridge::tests::fixture();
        let (session, rx) = Runtime::observed();
        let tasks = Tasks::default();
        let calls = PlayerCalls {
            exit: &session.exit,
            bridge: &bridge,
            scripts: Calls::new(Arc::new(schedule(&session.inbox)), Automation::default()),
        };
        let start = || {
            let (send, reply) = mpsc::channel();
            let cleanup = Cleanup(bridge.clone(), send);
            spawn_local(&session.inbox, &tasks, async move {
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
        cancel_player_tasks(None, &tasks, &rx);
        assert_eq!(healthy.try_recv().unwrap(), Ok("cleanup".into()));

        let interrupted = start();
        calls.finish(&Err(anyhow::anyhow!("Renderer failed")));
        cancel_player_tasks(None, &tasks, &rx);
        assert_eq!(interrupted.try_recv().unwrap(), Err(CallError::Stopped));
    }

    #[tokio::test(start_paused = true)]
    async fn player_failure_discards_a_sign_in_wakeup_without_taking_the_next_login_slot() {
        use crate::domain::{auth::LoginGate, testing::FakeLoader};

        static GATE: LoginGate = LoginGate::new();
        let (session, rx) = Runtime::observed();
        let loader = Rc::new(FakeLoader::new(|_, _| Err(CallError::Stopped)));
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
