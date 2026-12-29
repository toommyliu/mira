mod executor;

use std::{
    rc::Rc,
    sync::{Arc, OnceLock},
    thread,
};

pub(crate) use executor::Executor;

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
    bridge::{Bridge, BridgeError, Event, Packets},
    domain::{
        CombatCooldown,
        auth::Logins,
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
    scripting::{Calls, GameSession},
};

pub(crate) struct Launch {
    pub(crate) captured: PacketOutbox,
    pub(crate) automation: Automation,
    pub(crate) profiles: tokio::sync::watch::Receiver<Arc<ProfileLibrary>>,
    pub(crate) armies: Armies,
    pub(crate) roster: Viewer,
    pub(crate) span: tracing::Span,
}

impl Launch {
    pub(crate) fn into_session(
        self,
        logins: Logins,
    ) -> (Rc<GameSession>, Automation, PacketOutbox) {
        let bridge = Bridge::default();
        let counter_attacks = CounterAttacks::new(self.automation.game_settings().anti_counter, {
            let bridge = bridge.clone();
            move || bridge.subscribe_unbounded(counter_attack::wants)
        });
        let session = Rc::new(GameSession {
            bridge,
            logins: Rc::new(logins),
            armies: self.armies,
            roster: self.roster,
            counter_attacks,
            cooldown: CombatCooldown::default(),
            profiles: self.profiles,
        });
        (session, self.automation, self.captured)
    }
}

pub(crate) enum Output {
    AutoRelogin(auto_relogin::Report),
    Loading(u8),
    Loaded,
    Location(Option<world::Arrival>),
    Connection(ConnectionStatus),
    Beep,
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

pub(crate) struct Shutdown;

pub(crate) const UNEXPECTED_EXIT: &str = "The player exited unexpectedly.";

#[derive(Clone, Default)]
pub(crate) struct PlayerExit(Arc<ExitState>);

#[derive(Default)]
struct ExitState {
    result: OnceLock<Result<Shutdown, String>>,
    exited: tokio::sync::Notify,
}

impl PlayerExit {
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn fail(&self, reason: impl ToString) {
        self.0.result.get_or_init(|| Err(reason.to_string()));
        self.0.exited.notify_waiters();
    }

    pub(crate) fn shutdown(&self) {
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
pub(crate) struct SessionCalls<'a> {
    pub(crate) exit: &'a PlayerExit,
    pub(crate) bridge: &'a Bridge,
    pub(crate) scripts: Calls,
}

impl SessionCalls<'_> {
    fn fail(&self, reason: impl ToString) {
        // Cancelling a suspended task can call back into the game from Drop.
        self.bridge.detach();
        self.exit.fail(reason);
    }

    pub(crate) fn finish(self, result: &anyhow::Result<Shutdown>) {
        if let Err(error) = result {
            self.fail(error);
        }
    }
}

impl Drop for SessionCalls<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.fail(UNEXPECTED_EXIT);
        }
    }
}

fn subscribe<F: Fn(&Event) -> bool + 'static>(
    bridge: &Bridge,
) -> impl Fn(F) -> crate::bridge::Subscription + 'static {
    let bridge = bridge.clone();
    move |wants| bridge.subscribe(wants)
}

pub(crate) fn install_background_tasks(
    executor: &Executor,
    session: &GameSession,
    automation: &Automation,
    captured: PacketOutbox,
    policy: game_settings::Policy,
    emit: impl Fn(Output) + Clone + 'static,
) -> (impl Fn() + 'static, Rc<game_settings::World<Bridge>>) {
    let GameSession {
        bridge,
        logins,
        counter_attacks,
        cooldown,
        profiles,
        ..
    } = session;
    let (anti_afk, refresh_afk) = anti_afk::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_anti_afk(),
    );
    let (auto_zone, refresh_zones) = auto_zone::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_auto_zone(),
        auto_zone::random_point,
    );
    let (anti_counter, refresh_counters) = anti_counter::run(
        bridge.clone(),
        automation.watch_game_settings(),
        counter_attacks.clone(),
    );
    let beeps = emit.clone();
    let (drops, refresh_drops) = drops::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_drops(),
        automation.watch_quests(),
        move || beeps(Output::Beep),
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
    executor.spawn_local(anti_afk);
    executor.spawn_local(auto_zone);
    executor.spawn_local(anti_counter);
    executor.spawn_local(drops);
    let before_dispatch = move || {
        refresh_afk();
        refresh_zones();
        refresh_counters();
        refresh_drops();
    };
    let reports = emit.clone();
    let report = move |report| reports(Output::AutoRelogin(report));
    executor.spawn_local(
        cooldown
            .clone()
            .track(bridge.clone(), bridge.subscribe(CombatCooldown::wants)),
    );
    let reported = emit.clone();
    let online = automation.clone();
    let controller = sign_in::ConnectionController::new(
        logins.clone(),
        bridge.subscribe(sign_in::wants),
        bridge.watch_connection_dialog(),
        automation.watch_auto_relogin(),
        move |status| {
            online.set_online(matches!(status, ConnectionStatus::Online { .. }));
            reported(Output::Connection(status));
        },
        report,
    );
    let watched = bridge.clone();
    executor.spawn_local(async move {
        watched.ready().await;
        controller.run(watched).await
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
    executor.spawn_local(boosts::run(
        bridge.clone(),
        subscribe(bridge),
        automation.watch_boosts(),
    ));
    let fired = emit.clone();
    executor.spawn_local(watchdog::run(
        subscribe(bridge),
        automation.watch_scripts(),
        automation.watch_script_run(),
        move |fire| fired(Output::Watchdog(fire)),
    ));
    executor.spawn_local(player::land_moves(bridge.clone(), subscribe(bridge)));
    let located = emit.clone();
    executor.spawn_local(world::track_location(
        bridge.clone(),
        bridge.subscribe(world::moves),
        move |location| located(Output::Location(location)),
    ));
    let world = game_settings::World::new(bridge.clone());
    let settings = game_settings::run(
        world.clone(),
        automation.watch_game_settings(),
        policy,
        automation.watch_stage_frame_rate(),
        automation.watch_frame_rate_requests(),
        automation.watch_presentation(),
        {
            let automation = automation.clone();
            move |fps| automation.settle_frame_rate(fps)
        },
    );
    let settings_ready = bridge.clone();
    executor.spawn_local(async move {
        settings_ready.ready().await;
        settings.await
    });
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
    let loading_bridge = bridge.downgrade();
    executor.spawn_local(async move {
        loop {
            match loading.next().await {
                Ok(Event::Progress { percent }) => {
                    emit(Output::Loading(percent.clamp(0, 100) as u8));
                }
                Ok(_) => break,
                Err(_) => {
                    let Some(bridge) = loading_bridge.upgrade() else {
                        return;
                    };
                    if bridge.loaded() {
                        break;
                    }
                }
            }
        }
        emit(Output::Loaded);
    });
    (before_dispatch, world)
}

pub(crate) async fn run_command(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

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
}
