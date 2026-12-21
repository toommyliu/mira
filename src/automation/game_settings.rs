use std::{cell::Cell, rc::Rc, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use crate::{
    bridge::{BridgeError, Loader, settings},
    domain::auth,
};

const TICK: Duration = Duration::from_millis(500);
const MINIMAL_FPS: u32 = 2;
pub(crate) const BACKGROUND_FPS: u32 = 8;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RenderingMode {
    #[default]
    Full,
    InterfaceOnly,
    Minimal,
}

impl RenderingMode {
    pub(crate) const ALL: [RenderingMode; 3] = [
        RenderingMode::Full,
        RenderingMode::InterfaceOnly,
        RenderingMode::Minimal,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            RenderingMode::Full => "Full",
            RenderingMode::InterfaceOnly => "Interface only",
            RenderingMode::Minimal => "Minimal",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "RenderingMode", from = "RenderingMode")]
pub(crate) struct Rendering {
    mode: RenderingMode,
    resume: RenderingMode,
}

impl Rendering {
    pub(crate) fn mode(self) -> RenderingMode {
        self.mode
    }

    pub(crate) fn set(&mut self, mode: RenderingMode) {
        if mode != RenderingMode::Minimal {
            self.resume = mode;
        }
        self.mode = mode;
    }

    pub(crate) fn resume(&mut self) {
        self.mode = self.resume;
    }

    pub(crate) fn toggle(&mut self, mode: RenderingMode) {
        match mode {
            _ if self.mode != mode => self.set(mode),
            RenderingMode::Minimal => self.resume(),
            RenderingMode::Full | RenderingMode::InterfaceOnly => self.set(RenderingMode::Full),
        }
    }

    pub(crate) fn minimal(self) -> bool {
        self.mode == RenderingMode::Minimal
    }

    fn shows_world(self) -> bool {
        self.mode == RenderingMode::Full
    }
}

impl From<RenderingMode> for Rendering {
    fn from(mode: RenderingMode) -> Self {
        let mut rendering = Rendering::default();
        rendering.set(mode);
        rendering
    }
}

impl From<Rendering> for RenderingMode {
    fn from(rendering: Rendering) -> Self {
        rendering.mode()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    pub(crate) infinite_range: bool,
    pub(crate) provoke_cell: bool,
    pub(crate) enemy_magnet: bool,
    pub(crate) skip_cutscenes: bool,
    pub(crate) hide_players: bool,
    pub(crate) rendering: Rendering,
    #[serde(skip)]
    pub(crate) run_frame_rate: Option<u32>,
    pub(crate) animations: bool,
    pub(crate) collisions: bool,
    pub(crate) ads: bool,
    pub(crate) walk_speed: u32,
    pub(crate) custom_name: Option<String>,
    pub(crate) custom_guild: Option<String>,
    pub(crate) anti_counter: bool,
    pub(crate) anti_afk: bool,
    pub(crate) auto_zone: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Presentation {
    pub(crate) online: bool,
    pub(crate) unfocused_tab: bool,
    pub(crate) occluded_window: bool,
}

impl Presentation {
    pub(super) fn frame_rate_limit(self, minimal: bool) -> Option<u32> {
        if minimal {
            Some(MINIMAL_FPS)
        } else {
            (self.unfocused_tab || self.occluded_window).then_some(BACKGROUND_FPS)
        }
    }
}

pub(crate) struct FrameRate;

impl FrameRate {
    pub(crate) const RANGE: (u32, u32) = (1, 60);
    pub(crate) const DEFAULT: u32 = 24;
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            infinite_range: false,
            provoke_cell: false,
            enemy_magnet: false,
            skip_cutscenes: false,
            hide_players: false,
            rendering: Rendering::default(),
            run_frame_rate: None,
            animations: true,
            collisions: true,
            ads: true,
            walk_speed: 8,
            custom_name: None,
            custom_guild: None,
            anti_counter: true,
            anti_afk: false,
            auto_zone: false,
        }
    }
}

impl Settings {
    pub(crate) const WALK_SPEEDS: (u32, u32) = (1, 99);

    pub(crate) fn normalized(self) -> Self {
        let text = |value: Option<String>| {
            value
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        Self {
            run_frame_rate: self
                .run_frame_rate
                .map(|fps| fps.clamp(FrameRate::RANGE.0, FrameRate::RANGE.1)),
            walk_speed: self
                .walk_speed
                .clamp(Self::WALK_SPEEDS.0, Self::WALK_SPEEDS.1),
            custom_name: text(self.custom_name),
            custom_guild: text(self.custom_guild),
            ..self
        }
    }

    fn for_loader(&self) -> Self {
        Self {
            skip_cutscenes: self.skip_cutscenes || self.rendering.minimal(),
            ..self.clone()
        }
    }

    fn needs_tick(&self, applied: &Self, online: bool) -> bool {
        if !online {
            return self.custom_name != applied.custom_name
                || self.custom_guild != applied.custom_guild;
        }
        self != applied
            || self.infinite_range
            || self.provoke_cell
            || self.enemy_magnet
            || self.walk_speed != Self::default().walk_speed
    }
}

// Both the settings task and the pre-draw correction run on the player thread.
// Only the task may change visibility. A draw can repeat an applied hide, even
// if the requested mode changes twice before the task next runs.
pub(crate) struct World<L> {
    loader: L,
    mode: Cell<Option<RenderingMode>>,
}

impl<L: Loader> World<L> {
    pub(crate) fn new(loader: L) -> Rc<Self> {
        Rc::new(Self {
            loader,
            mode: Cell::new(Some(RenderingMode::Full)),
        })
    }

    pub(crate) fn refresh_interface(&self) {
        if self.mode.get() == Some(RenderingMode::InterfaceOnly)
            && let Err(error) = settings::set_world_visible(&self.loader, false)
        {
            tracing::debug!(%error, "couldn't hide the world behind the interface");
        }
    }

    fn apply(&self, rendering: &Rendering) -> Result<(), BridgeError> {
        // Either call can fail after changing the game. Reapply both on the
        // next attempt, including when the user returns to the previous mode.
        self.mode.set(None);
        settings::set_world_visible(&self.loader, rendering.shows_world())?;
        settings::set_aura_huds_active(&self.loader, !rendering.minimal())?;
        self.mode.set(Some(rendering.mode()));
        Ok(())
    }
}

pub(crate) async fn run(
    world: Rc<World<impl Loader>>,
    mut settings: watch::Receiver<Settings>,
    stage_frame_rate: impl Fn() -> Option<u32>,
    mut stage_frame_rate_changes: watch::Receiver<Option<u32>>,
    mut frame_rate_requests: watch::Receiver<Option<u32>>,
    mut presentation: watch::Receiver<Presentation>,
    settle: impl Fn(u32),
) {
    let mut desired = settings.borrow_and_update().for_loader();
    let mut applied = Settings::default();
    let mut stage = Stage {
        run_frame_rate: desired.run_frame_rate.take(),
        ..Stage::default()
    };
    frame_rate_requests.mark_changed();
    let mut request = None;
    let mut next_tick = None;
    let mut online = false;
    loop {
        // The stage is asked for its rate before a request or a limit acts, so neither works from
        // a rate the game has already replaced.
        stage.observe(stage_frame_rate());
        let display = *presentation.borrow_and_update();
        // AQW recreates the world, aura panels and movie layer on login.
        if display.online && !online {
            if desired.skip_cutscenes {
                applied.skip_cutscenes = false;
            }
            if !desired.rendering.shows_world() {
                world.mode.set(None);
                step(&world, &desired, &mut applied, false);
            }
        }
        online = display.online;
        let minimal = display.online && desired.rendering.minimal();
        if frame_rate_requests.has_changed().unwrap_or(false) {
            request = *frame_rate_requests.borrow_and_update();
        }
        if let Some(fps) = request
            && (display.online || !settings.borrow().rendering.minimal())
        {
            stage.request(fps);
            request = None;
        }
        stage.limit = display.frame_rate_limit(minimal);
        stage.apply(&world.loader);
        if let Some(fps) = stage.settled() {
            settle(fps);
        }
        let refresh_game = desired.needs_tick(&applied, display.online)
            || (display.online && world.mode.get().is_none());
        let ticking = refresh_game || stage.pending().is_some();
        next_tick = ticking.then(|| next_tick.unwrap_or_else(|| Instant::now() + TICK));
        tokio::select! {
            changed = settings.changed() => {
                if changed.is_err() {
                    return;
                }
                desired = settings.borrow_and_update().for_loader();
                stage.run_frame_rate = desired.run_frame_rate.take();
                if desired != applied || world.mode.get().is_none() {
                    step(&world, &desired, &mut applied, false);
                }
            }
            changed = stage_frame_rate_changes.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            changed = frame_rate_requests.changed() => {
                if changed.is_err() {
                    return;
                }
                frame_rate_requests.mark_changed();
            }
            changed = presentation.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = sleep_until(next_tick.unwrap_or_else(Instant::now)), if ticking => {
                next_tick = None;
                if refresh_game {
                    step(&world, &desired, &mut applied, true);
                }
            }
        }
    }
}

#[derive(Default)]
struct Stage {
    own: Option<u32>,
    requested: bool,
    run_frame_rate: Option<u32>,
    limit: Option<u32>,
    current: Option<u32>,
}

impl Stage {
    fn observe(&mut self, fps: Option<u32>) {
        if fps.is_none() || fps == self.current {
            return;
        }
        self.current = fps;
        if !self.requested {
            self.own = fps;
        }
    }

    fn request(&mut self, fps: u32) {
        self.own = Some(fps);
        self.requested = true;
    }

    fn pending(&self) -> Option<(u32, bool)> {
        let own = self.own?;
        let fps = self.run_frame_rate.unwrap_or(own);
        let fps = self.limit.map_or(fps, |limit| fps.min(limit));
        // A request can match the temporary stage rate without ever having been saved.
        let save = self.requested && self.run_frame_rate.is_none() && fps == own;
        (save || self.current != Some(fps)).then_some((fps, save))
    }

    fn settled(&self) -> Option<u32> {
        self.current.filter(|_| self.pending().is_none())
    }

    fn apply(&mut self, loader: &impl Loader) {
        let Some((fps, save)) = self.pending() else {
            return;
        };
        let result = if save {
            settings::set_frame_rate(loader, whole(fps))
        } else {
            settings::set_stage_frame_rate(loader, whole(fps))
        };
        if let Err(error) = result {
            tracing::debug!(%error, "couldn't apply the frame rate");
            return;
        }
        self.current = Some(fps);
        if save {
            self.requested = false;
        }
    }
}

fn step(world: &World<impl Loader>, desired: &Settings, applied: &mut Settings, tick: bool) {
    let loader = &world.loader;
    applied.provoke_cell = desired.provoke_cell;
    applied.enemy_magnet = desired.enemy_magnet;
    if tick && desired == applied && world.mode.get().is_some() {
        let speed = if desired.walk_speed == Settings::default().walk_speed {
            0
        } else {
            whole(desired.walk_speed)
        };
        if let Err(error) = settings::refresh(
            loader,
            desired.infinite_range,
            speed,
            desired.provoke_cell,
            desired.enemy_magnet,
        ) {
            tracing::debug!(%error, "couldn't refresh game settings");
        }
        return;
    }
    applied.anti_counter = desired.anti_counter;
    applied.anti_afk = desired.anti_afk;
    applied.auto_zone = desired.auto_zone;
    sync(
        &desired.custom_name,
        &mut applied.custom_name,
        false,
        |name| match name {
            Some(name) => settings::set_custom_name(loader, name),
            None => settings::reset_custom_name(loader),
        },
    );
    sync(
        &desired.custom_guild,
        &mut applied.custom_guild,
        false,
        |guild| match guild {
            Some(guild) => settings::set_custom_guild(loader, guild),
            None => settings::reset_custom_guild(loader),
        },
    );
    let in_game = auth::in_game(loader).unwrap_or_else(|error| {
        tracing::debug!(%error, "game settings skipped a tick");
        false
    });
    if in_game || !desired.infinite_range {
        sync(
            &desired.infinite_range,
            &mut applied.infinite_range,
            tick && desired.infinite_range,
            |enabled| settings::set_infinite_range(loader, *enabled),
        );
    }
    if in_game || desired.animations {
        sync(&desired.animations, &mut applied.animations, false, |on| {
            settings::set_animations_enabled(loader, *on)
        });
    }
    if in_game || !desired.skip_cutscenes {
        sync(
            &desired.skip_cutscenes,
            &mut applied.skip_cutscenes,
            false,
            |enabled| settings::set_skip_cutscenes(loader, *enabled),
        );
    }
    if !in_game {
        return;
    }
    let default = Settings::default();
    sync(
        &desired.hide_players,
        &mut applied.hide_players,
        false,
        |hide| settings::set_other_players_visible(loader, !hide),
    );
    sync(&desired.collisions, &mut applied.collisions, false, |on| {
        settings::set_collisions_enabled(loader, *on)
    });
    sync(&desired.ads, &mut applied.ads, false, |visible| {
        settings::set_ads_visible(loader, *visible)
    });
    sync(
        &desired.rendering,
        &mut applied.rendering,
        world.mode.get().is_none(),
        |rendering| world.apply(rendering),
    );
    sync(
        &desired.walk_speed,
        &mut applied.walk_speed,
        tick && desired.walk_speed != default.walk_speed,
        |speed| settings::set_walk_speed(loader, whole(*speed)),
    );
    if !tick {
        return;
    }
    let act = |enabled: bool, action: fn(&_) -> Result<(), BridgeError>| {
        if enabled && let Err(error) = action(loader) {
            tracing::debug!(%error, "a game settings action failed");
        }
    };
    act(desired.provoke_cell, settings::provoke_cell);
    act(desired.enemy_magnet, settings::enemy_magnet);
}

fn sync<T: Clone + PartialEq>(
    desired: &T,
    applied: &mut T,
    again: bool,
    send: impl FnOnce(&T) -> Result<(), BridgeError>,
) {
    if !again && desired == applied {
        return;
    }
    match send(desired) {
        Ok(()) => *applied = desired.clone(),
        Err(error) => tracing::debug!(%error, "couldn't apply a game setting"),
    }
}

fn whole(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::{
        bridge::Value,
        domain::testing::{FakeLoader, readiness},
    };

    type Sent = Rc<RefCell<Vec<(&'static str, Vec<Value>)>>>;

    fn start(
        in_game: Rc<RefCell<bool>>,
        settings: Settings,
    ) -> (Sent, Rc<FakeLoader>, watch::Sender<Settings>, Rates) {
        let sent = Sent::default();
        let log = sent.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => {
                    readiness(*in_game.borrow(), *in_game.borrow(), *in_game.borrow())
                }
                _ => {
                    log.borrow_mut().push((callback, args.to_vec()));
                    Value::Null
                }
            })
        }));
        let (sender, receiver) = watch::channel(settings);
        let (stage, reports) = watch::channel(None);
        let (requests, requested) = watch::channel(None);
        let (display, presentation) = watch::channel(Presentation {
            online: true,
            ..Presentation::default()
        });
        let (applied, live) = (stage.clone(), stage.clone());
        let world = World::new(loader.clone());
        let running = run(
            world.clone(),
            receiver,
            move || *live.borrow(),
            reports,
            requested,
            presentation,
            move |fps| {
                applied.send_if_modified(|current| current.replace(fps) != Some(fps));
            },
        );
        tokio::task::spawn_local(running);
        (
            sent,
            loader,
            sender,
            Rates {
                world,
                stage,
                requests,
                display,
            },
        )
    }

    struct Rates {
        world: Rc<World<Rc<FakeLoader>>>,
        stage: watch::Sender<Option<u32>>,
        requests: watch::Sender<Option<u32>>,
        display: watch::Sender<Presentation>,
    }

    type Automation = crate::automation::settings::Automation;

    pub(crate) fn frame_rates(ready: impl Fn() -> bool + 'static) -> (Sent, Automation) {
        frame_rates_with(ready, Rc::default())
    }

    fn frame_rates_with(
        ready: impl Fn() -> bool + 'static,
        unsampled: Rc<Cell<Option<u32>>>,
    ) -> (Sent, Automation) {
        let sent = Sent::default();
        let log = sent.clone();
        let applied = unsampled.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, args| {
            if matches!(
                callback,
                "settings.setFrameRate" | "settings.setStageFrameRate"
            ) {
                if !ready() {
                    return Err(BridgeError::NotReady(callback));
                }
                applied.set(None);
                log.borrow_mut().push((callback, args.to_vec()));
            }
            assert_ne!(
                callback, "settings.refresh",
                "frame rate retries have no game settings to refresh"
            );
            Ok(Value::Bool(true))
        }));
        let automation = Automation::default();
        automation.set_online(true);
        let (stage, live) = (automation.clone(), automation.watch_stage_frame_rate());
        tokio::task::spawn_local(run(
            World::new(loader),
            automation.watch_game_settings(),
            move || unsampled.get().or(*live.borrow()),
            automation.watch_stage_frame_rate(),
            automation.watch_frame_rate_requests(),
            automation.watch_presentation(),
            move |fps| stage.settle_frame_rate(fps),
        ));
        (sent, automation)
    }

    pub(crate) fn set(fps: f64) -> (&'static str, Vec<Value>) {
        ("settings.setFrameRate", vec![Value::Number(fps)])
    }

    pub(crate) fn stage(fps: f64) -> (&'static str, Vec<Value>) {
        ("settings.setStageFrameRate", vec![Value::Number(fps)])
    }

    pub(crate) async fn ticks(count: u32) {
        sleep(TICK * count + TICK / 2).await;
    }

    pub(crate) fn drain(sent: &Sent) -> Vec<(&'static str, Vec<Value>)> {
        sent.borrow_mut().drain(..).collect()
    }

    fn refresh(range: bool, speed: i32, provoke: bool, magnet: bool) -> (&'static str, Vec<Value>) {
        (
            "settings.refresh",
            vec![
                Value::Bool(range),
                Value::Number(f64::from(speed)),
                Value::Bool(provoke),
                Value::Bool(magnet),
            ],
        )
    }

    #[test]
    fn repeated_settings_take_one_game_call_per_tick() {
        let loader = FakeLoader::new(|name, args| {
            if name == "settings.refresh" {
                assert_eq!(args, refresh(true, 20, true, true).1);
            }
            Ok(match name {
                "player.getReadiness" => readiness(true, true, true),
                _ => Value::Null,
            })
        });
        let world = World::new(loader);
        let settings = Settings {
            infinite_range: true,
            provoke_cell: true,
            enemy_magnet: true,
            walk_speed: 20,
            ..Settings::default()
        };
        let mut applied = Settings::default();
        step(&world, &settings, &mut applied, false);
        let before = world.loader.total_calls();
        step(&world, &settings, &mut applied, true);
        assert_eq!(world.loader.total_calls() - before, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_defaults_leave_the_game_alone() {
        LocalSet::new()
            .run_until(async {
                let (sent, loader, _settings, _frame_rate) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                ticks(4).await;
                assert!(drain(&sent).is_empty());
                assert_eq!(loader.count("player.getReadiness"), 0);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn infinite_range_refreshes_once_per_tick_and_restores_once_even_after_logout() {
        LocalSet::new()
            .run_until(async {
                let in_game = Rc::new(RefCell::new(true));
                let (sent, loader, settings, _rates) = start(in_game.clone(), Settings::default());
                tokio::task::yield_now().await;
                let range = |on| ("settings.setInfiniteRange", vec![Value::Bool(on)]);
                settings.send_modify(|game| game.infinite_range = true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [range(true)]);
                ticks(2).await;
                let tick = refresh(true, 0, false, false);
                assert_eq!(drain(&sent), [tick.clone(), tick]);
                assert_eq!(loader.count("player.getReadiness"), 1);

                *in_game.borrow_mut() = false;
                settings.send_modify(|game| game.infinite_range = false);
                ticks(3).await;
                assert_eq!(drain(&sent), [range(false)]);
                assert_eq!(loader.count("player.getReadiness"), 2);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_animation_limiter_stops_after_logout_without_waiting_for_reconnect() {
        LocalSet::new()
            .run_until(async {
                let in_game = Rc::new(RefCell::new(true));
                let (sent, loader, settings, _rates) = start(in_game.clone(), Settings::default());
                tokio::task::yield_now().await;
                let animations = |on| ("settings.setAnimationsEnabled", vec![Value::Bool(on)]);
                settings.send_modify(|game| game.animations = false);
                ticks(2).await;
                assert_eq!(drain(&sent), [animations(false)]);

                *in_game.borrow_mut() = false;
                settings.send_modify(|game| game.animations = true);
                ticks(2).await;
                assert_eq!(drain(&sent), [animations(true)]);
                assert_eq!(loader.count("player.getReadiness"), 2);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_loader_setting_is_sent_once_per_change() {
        LocalSet::new()
            .run_until(async {
                let (sent, _loader, settings, _frame_rate) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                tokio::task::yield_now().await;
                settings.send_modify(|settings| settings.hide_players = true);
                ticks(4).await;
                assert_eq!(
                    drain(&sent),
                    [("settings.setOtherPlayersVisible", vec![Value::Bool(false)])]
                );
                settings.send_modify(|settings| settings.custom_name = Some("player1".into()));
                settings.send_modify(|settings| settings.hide_players = false);
                settings.send_modify(|settings| settings.ads = false);
                ticks(2).await;
                assert_eq!(
                    drain(&sent),
                    [
                        (
                            "settings.setCustomName",
                            vec![Value::String("player1".into())]
                        ),
                        ("settings.setOtherPlayersVisible", vec![Value::Bool(true)]),
                        ("settings.setAdsVisible", vec![Value::Bool(false)]),
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_value_the_game_owns_is_reapplied_until_set_back_to_its_default() {
        LocalSet::new()
            .run_until(async {
                let (sent, _loader, settings, _frame_rate) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                tokio::task::yield_now().await;
                settings.send_modify(|settings| settings.walk_speed = 20);
                ticks(3).await;
                let walk = ("settings.setWalkSpeed", vec![Value::Number(20.0)]);
                let tick = refresh(false, 20, false, false);
                assert_eq!(drain(&sent), [walk, tick.clone(), tick.clone(), tick]);
                settings.send_modify(|settings| settings.walk_speed = 8);
                ticks(3).await;
                assert_eq!(
                    drain(&sent),
                    [("settings.setWalkSpeed", vec![Value::Number(8.0)])]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn out_of_game_it_waits_then_applies_and_repeats_actions() {
        LocalSet::new()
            .run_until(async {
                let in_game = Rc::new(RefCell::new(false));
                let (sent, _loader, _settings, _frame_rate) = start(
                    in_game.clone(),
                    Settings {
                        provoke_cell: true,
                        collisions: false,
                        custom_name: Some("player1".into()),
                        ..Settings::default()
                    },
                );
                ticks(3).await;
                assert_eq!(
                    drain(&sent),
                    [(
                        "settings.setCustomName",
                        vec![Value::String("player1".into())]
                    )]
                );
                *in_game.borrow_mut() = true;
                ticks(2).await;

                assert_eq!(
                    drain(&sent),
                    [
                        ("settings.setCollisionsEnabled", vec![Value::Bool(false)]),
                        ("settings.provokeCell", vec![]),
                        refresh(false, 0, true, false),
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_frame_rate_from_mira_is_applied_once_and_the_game_can_take_over() {
        LocalSet::new()
            .run_until(async {
                let (sent, _loader, _settings, rates) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                tokio::task::yield_now().await;
                rates.requests.send_replace(Some(15));
                ticks(3).await;
                assert_eq!(drain(&sent), [set(15.0)]);
                rates.stage.send_replace(Some(60));
                ticks(2).await;
                assert!(drain(&sent).is_empty());
                rates.requests.send_replace(Some(15));
                ticks(1).await;
                assert_eq!(drain(&sent), [set(15.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_frame_rate_restores_the_stage_without_polling_the_game() {
        LocalSet::new()
            .run_until(async {
                let (sent, loader, settings, rates) = start(
                    Rc::new(RefCell::new(true)),
                    Settings {
                        run_frame_rate: Some(12),
                        ..Settings::default()
                    },
                );
                rates.stage.send_replace(Some(24));
                ticks(3).await;
                assert_eq!(drain(&sent), [stage(12.0)]);
                settings.send_modify(|settings| settings.run_frame_rate = Some(48));
                ticks(3).await;
                assert_eq!(drain(&sent), [stage(48.0)]);
                settings.send_modify(|settings| settings.run_frame_rate = None);
                ticks(3).await;
                assert_eq!(drain(&sent), [stage(24.0)]);
                assert_eq!(loader.count("player.getReadiness"), 0);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_rate_is_temporary_until_the_user_requests_it() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                let run = crate::ids::RunId(1);
                let configure = || {
                    automation.update_game_settings_for_run(
                        run,
                        crate::automation::config::SettingsPatch {
                            frame_rate: Some(60),
                            ..Default::default()
                        },
                    );
                };
                automation.observe_frame_rate(15.0);
                configure();
                tokio::task::yield_now().await;
                automation.end_run(run);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(60.0), stage(15.0)]);

                configure();
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(60.0)]);

                automation.set_frame_rate(60);
                ticks(1).await;
                automation.end_run(run);
                ticks(1).await;
                assert_eq!(drain(&sent), [set(60.0)]);
                assert_eq!(automation.frame_rate(), Some(60));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_frame_rate_respects_limits_and_preserves_later_requests() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                automation.observe_frame_rate(24.0);
                automation.update_game_settings(|settings| settings.run_frame_rate = Some(48));
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(48.0)]);
                automation.set_frame_rate(30);
                tokio::task::yield_now().await;
                assert_eq!(automation.frame_rate(), Some(48));
                assert!(drain(&sent).is_empty());

                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.update_game_settings(|settings| {
                    settings.rendering.set(RenderingMode::Minimal)
                });
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(2.0)]);
                automation.update_game_settings(|settings| settings.run_frame_rate = None);
                tokio::task::yield_now().await;
                assert!(drain(&sent).is_empty());
                automation.update_game_settings(|settings| settings.rendering.resume());
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [set(30.0)]);
            })
            .await;
    }

    #[test]
    fn run_frame_rates_are_clamped_and_never_persisted() {
        for (fps, expected) in [(0, 1), (100, 60)] {
            let settings = Settings {
                run_frame_rate: Some(fps),
                ..Settings::default()
            }
            .normalized();
            assert_eq!(settings.run_frame_rate, Some(expected));
            let saved = serde_json::to_value(settings).unwrap();
            assert!(saved.get("runFrameRate").is_none());
        }
        let loaded: Settings =
            serde_json::from_value(serde_json::json!({"runFrameRate": 12})).unwrap();
        assert_eq!(loaded.run_frame_rate, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_draw_cannot_hide_the_world_for_an_unapplied_interface_mode() {
        LocalSet::new()
            .run_until(async {
                let (sent, loader, settings, rates) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                tokio::task::yield_now().await;
                let before = loader.total_calls();
                settings.send_modify(|game| game.rendering.set(RenderingMode::InterfaceOnly));
                // A resize can break the player's message drain before the settings task runs.
                rates.world.refresh_interface();
                settings.send_modify(|game| game.rendering.set(RenderingMode::Full));
                ticks(2).await;
                assert_eq!(loader.total_calls(), before);

                settings.send_modify(|game| game.rendering.set(RenderingMode::InterfaceOnly));
                tokio::task::yield_now().await;
                drain(&sent);
                rates.world.refresh_interface();
                assert_eq!(
                    drain(&sent),
                    [("settings.setWorldVisible", vec![Value::Bool(false)])]
                );
                settings.send_modify(|game| game.rendering.set(RenderingMode::Full));
                tokio::task::yield_now().await;
                assert!(
                    drain(&sent).contains(&("settings.setWorldVisible", vec![Value::Bool(true)]))
                );
                rates.world.refresh_interface();
                assert!(drain(&sent).is_empty());
            })
            .await;
    }

    #[test]
    fn restoring_full_after_a_failed_hud_update_restores_the_world() {
        let visible = Rc::new(Cell::new(true));
        let seen = visible.clone();
        let world = World::new(FakeLoader::new(move |callback, args| {
            match callback {
                "player.getReadiness" => return Ok(readiness(true, true, true)),
                "settings.setWorldVisible" => seen.set(args[0] == Value::Bool(true)),
                "settings.setAuraHudsActive" if !seen.get() => {
                    return Err(BridgeError::NotReady(callback));
                }
                _ => {}
            }
            Ok(Value::Null)
        }));
        let mut applied = Settings::default();
        let minimal = Settings {
            rendering: RenderingMode::Minimal.into(),
            ..Settings::default()
        };
        step(&world, &minimal, &mut applied, false);
        assert!(!visible.get());
        assert_eq!(applied.rendering.mode(), RenderingMode::Full);
        step(&world, &Settings::default(), &mut applied, false);
        assert!(visible.get());
    }

    #[tokio::test(start_paused = true)]
    async fn skipping_cutscenes_stays_idle_across_rendering_changes_and_rebinds_on_login() {
        LocalSet::new()
            .run_until(async {
                let (sent, loader, settings, rates) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                tokio::task::yield_now().await;
                settings.send_modify(|game| game.skip_cutscenes = true);
                ticks(2).await;
                let skip = |enabled| ("settings.setSkipCutscenes", vec![Value::Bool(enabled)]);
                assert_eq!(drain(&sent), [skip(true)]);
                for mode in [
                    RenderingMode::InterfaceOnly,
                    RenderingMode::Full,
                    RenderingMode::Minimal,
                ] {
                    settings.send_modify(|game| game.rendering.set(mode));
                    tokio::task::yield_now().await;
                    let settled = loader.total_calls();
                    ticks(4).await;
                    assert_eq!(loader.total_calls(), settled);
                }
                settings.send_modify(|game| game.rendering.resume());
                ticks(1).await;
                assert_eq!(loader.count("settings.setSkipCutscenes"), 1);
                drain(&sent);
                rates.display.send_modify(|state| state.online = false);
                ticks(1).await;
                rates.display.send_modify(|state| state.online = true);
                ticks(2).await;
                assert_eq!(drain(&sent), [skip(true)]);
                settings.send_modify(|game| game.skip_cutscenes = false);
                ticks(2).await;
                assert_eq!(drain(&sent), [skip(false)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn minimal_rendering_leaves_a_settled_game_idle() {
        LocalSet::new()
            .run_until(async {
                let (sent, loader, settings, rates) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                rates.stage.send_replace(Some(24));
                tokio::task::yield_now().await;
                settings.send_modify(|game| game.rendering.set(RenderingMode::Minimal));
                tokio::task::yield_now().await;
                assert_eq!(loader.count("settings.setAuraHudsActive"), 1);
                assert!(drain(&sent).contains(&stage(2.0)));
                let before = loader.total_calls();
                ticks(20).await;
                assert_eq!(loader.total_calls(), before);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn minimal_rendering_reapplies_once_when_the_new_world_is_ready() {
        LocalSet::new()
            .run_until(async {
                let ready = Rc::new(RefCell::new(true));
                let (sent, loader, settings, rates) = start(ready.clone(), Settings::default());
                tokio::task::yield_now().await;
                settings.send_modify(|game| game.rendering.set(RenderingMode::Minimal));
                ticks(1).await;
                let hidden = [
                    ("settings.setSkipCutscenes", vec![Value::Bool(true)]),
                    ("settings.setWorldVisible", vec![Value::Bool(false)]),
                    ("settings.setAuraHudsActive", vec![Value::Bool(false)]),
                ];
                assert_eq!(drain(&sent), hidden);
                *ready.borrow_mut() = false;
                rates.display.send_modify(|state| state.online = false);
                ticks(1).await;
                rates.display.send_modify(|state| state.online = true);
                ticks(1).await;
                assert!(drain(&sent).is_empty());
                *ready.borrow_mut() = true;
                ticks(3).await;
                assert_eq!(drain(&sent), hidden);
                let settled = loader.total_calls();
                ticks(2).await;
                assert_eq!(loader.total_calls(), settled);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn minimal_rendering_holds_two_fps_then_restores_the_rate_it_replaced() {
        LocalSet::new()
            .run_until(async {
                let (sent, _loader, settings, rates) =
                    start(Rc::new(RefCell::new(true)), Settings::default());
                let world = |visible| ("settings.setWorldVisible", vec![Value::Bool(visible)]);
                let auras = |active| ("settings.setAuraHudsActive", vec![Value::Bool(active)]);
                let skip = |on| ("settings.setSkipCutscenes", vec![Value::Bool(on)]);
                rates.stage.send_replace(Some(24));
                tokio::task::yield_now().await;
                settings.send_modify(|settings| settings.rendering.set(RenderingMode::Minimal));
                ticks(2).await;
                assert_eq!(
                    drain(&sent),
                    [skip(true), world(false), auras(false), stage(2.0)]
                );
                rates.stage.send_replace(Some(2));
                rates.stage.send_replace(Some(30));
                tokio::task::yield_now().await;
                rates.requests.send_replace(Some(48));
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(2.0)]);
                settings.send_modify(|settings| settings.rendering.resume());
                ticks(2).await;
                assert_eq!(
                    drain(&sent),
                    [skip(false), world(true), auras(true), set(48.0)]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn frame_rates_set_during_minimal_rendering_are_ignored() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                automation.observe_frame_rate(48.0);
                tokio::task::yield_now().await;
                automation.update_game_settings(|settings| {
                    settings.rendering.set(RenderingMode::Minimal)
                });
                ticks(1).await;
                automation.observe_frame_rate(2.0);
                assert_eq!(automation.set_frame_rate(30), Some(2));
                assert_eq!(automation.frame_rate(), Some(2));
                tokio::task::yield_now().await;
                automation.update_game_settings(|settings| settings.rendering.resume());
                ticks(1).await;
                assert_eq!(drain(&sent), [stage(2.0), stage(48.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_tab_background_holds_eight_fps_then_returns_to_its_own_rate() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                automation.observe_frame_rate(24.0);
                tokio::task::yield_now().await;
                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                assert_eq!(automation.frame_rate(), Some(8));

                automation.observe_frame_rate(24.0);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)], "the game put its rate back");

                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(24.0)]);

                automation.set_occluded(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.set_unfocused(true);
                automation.set_occluded(false);
                tokio::task::yield_now().await;
                assert!(drain(&sent).is_empty());
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(24.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_requested_in_the_background_outlasts_the_stage_reporting_the_limit() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                automation.observe_frame_rate(24.0);
                tokio::task::yield_now().await;
                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);

                automation.set_frame_rate(30);
                tokio::task::yield_now().await;
                assert_eq!(automation.frame_rate(), Some(8));
                automation.observe_frame_rate(30.0);
                tokio::task::yield_now().await;
                assert_eq!(
                    drain(&sent),
                    [stage(8.0)],
                    "the game went to that rate itself"
                );
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [set(30.0)]);

                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.set_frame_rate(5);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [set(5.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_the_game_chose_is_read_before_a_request_or_a_limit_acts() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                automation.observe_frame_rate(24.0);
                tokio::task::yield_now().await;
                automation.observe_frame_rate(48.0);
                automation.set_frame_rate(24);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [set(24.0)]);

                automation.observe_frame_rate(48.0);
                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(48.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_the_game_chose_is_kept_when_the_tab_leaves_the_foreground_before_it_is_sampled()
    {
        LocalSet::new()
            .run_until(async {
                let unsampled = Rc::new(Cell::new(None));
                let (sent, automation) = frame_rates_with(|| true, unsampled.clone());
                automation.observe_frame_rate(30.0);
                tokio::task::yield_now().await;
                unsampled.set(Some(48));
                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(8.0)]);
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(48.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_requested_rate_is_retried_until_the_loader_takes_it() {
        LocalSet::new()
            .run_until(async {
                let ready = Rc::new(Cell::new(false));
                let (sent, automation) = frame_rates({
                    let ready = ready.clone();
                    move || ready.get()
                });
                automation.set_online(false);
                tokio::task::yield_now().await;
                automation.set_frame_rate(5);
                tokio::task::yield_now().await;
                automation.observe_frame_rate(24.0);
                ticks(1).await;
                assert!(drain(&sent).is_empty());
                ready.set(true);
                ticks(1).await;
                assert_eq!(drain(&sent), [set(5.0)]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_limit_never_raises_the_rate() {
        LocalSet::new()
            .run_until(async {
                let (sent, automation) = frame_rates(|| true);
                tokio::task::yield_now().await;
                automation.set_frame_rate(5);
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [set(5.0)]);
                automation.set_unfocused(true);
                tokio::task::yield_now().await;
                assert!(drain(&sent).is_empty());

                automation.update_game_settings(|settings| {
                    settings.rendering.set(RenderingMode::Minimal)
                });
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(2.0)]);
                automation.update_game_settings(|settings| settings.rendering.resume());
                tokio::task::yield_now().await;
                assert_eq!(drain(&sent), [stage(5.0)]);
                automation.set_unfocused(false);
                tokio::task::yield_now().await;
                assert!(drain(&sent).is_empty());
            })
            .await;
    }

    #[test]
    fn resuming_from_minimal_returns_to_the_mode_it_paused() {
        for mode in [RenderingMode::Full, RenderingMode::InterfaceOnly] {
            let mut rendering = Rendering::default();
            rendering.set(mode);
            rendering.set(RenderingMode::Minimal);
            assert_eq!(serde_json::to_value(rendering).unwrap(), "minimal");
            rendering.resume();
            assert_eq!(rendering.mode(), mode);
        }
        let mut rendering = Rendering::default();
        rendering.set(RenderingMode::InterfaceOnly);
        rendering.set(RenderingMode::Minimal);
        rendering.set(RenderingMode::Full);
        rendering.resume();
        assert_eq!(rendering.mode(), RenderingMode::Full);
    }

    #[test]
    fn toggling_a_mode_off_returns_to_where_it_was_turned_on() {
        let mut rendering = Rendering::default();
        rendering.set(RenderingMode::InterfaceOnly);
        rendering.toggle(RenderingMode::Minimal);
        assert_eq!(rendering.mode(), RenderingMode::Minimal);
        rendering.toggle(RenderingMode::Minimal);
        assert_eq!(rendering.mode(), RenderingMode::InterfaceOnly);
        rendering.toggle(RenderingMode::InterfaceOnly);
        assert_eq!(rendering.mode(), RenderingMode::Full);
        rendering.toggle(RenderingMode::Minimal);
        rendering.toggle(RenderingMode::InterfaceOnly);
        assert_eq!(rendering.mode(), RenderingMode::InterfaceOnly);
        rendering.toggle(RenderingMode::InterfaceOnly);
        assert_eq!(rendering.mode(), RenderingMode::Full);
    }

    #[tokio::test(start_paused = true)]
    async fn changes_arriving_faster_than_a_tick_do_not_postpone_actions() {
        LocalSet::new()
            .run_until(async {
                let (sent, _loader, settings, _frame_rate) = start(
                    Rc::new(RefCell::new(true)),
                    Settings {
                        provoke_cell: true,
                        ..Settings::default()
                    },
                );
                for speed in 0..20 {
                    sleep(TICK * 2 / 5).await;
                    settings.send_modify(|settings| settings.walk_speed = 10 + speed);
                }
                let provoked = drain(&sent)
                    .into_iter()
                    .filter(|(callback, args)| {
                        *callback == "settings.provokeCell"
                            || (*callback == "settings.refresh" && args[2] == Value::Bool(true))
                    })
                    .count();
                assert!(provoked >= 7, "provoked {provoked} times in 8 ticks");
            })
            .await;
    }
}
