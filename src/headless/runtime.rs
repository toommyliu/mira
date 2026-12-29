use std::{
    rc::Rc,
    sync::{Arc, mpsc},
    time::Duration,
};

use tokio::sync::{oneshot, watch};

use super::{Resources, Runtime, Session};
use crate::{
    bridge::Bridge,
    domain::{
        CombatCooldown,
        auth::{Credentials, LOGIN_GATE, Logins, Request as AuthRequest},
        counter_attack::{self, CounterAttacks},
    },
    scripting::{self, Calls, GameSession, ToPlayer},
    session::{self, Command, Executor, Launch, Output, PlayerExit, SessionCalls, Shutdown},
    worker::Worker,
};

pub(crate) enum Msg {
    Poll(async_task::Runnable),
    Script(ToPlayer),
    Command(Command),
    SignIn {
        credentials: Credentials,
        server: Option<String>,
    },
    Relog,
    Stop,
    #[cfg(test)]
    Probe(oneshot::Sender<usize>),
    #[cfg(test)]
    Panic,
}

impl Runtime {
    #[cfg(test)]
    pub(crate) fn observed() -> (Self, mpsc::Receiver<Msg>) {
        let (inbox, rx) = mpsc::channel();
        let runtime = Self {
            inbox,
            exit: PlayerExit::default(),
            running: Some(watch::channel(()).0),
        };
        (runtime, rx)
    }

    pub(crate) fn spawn(
        resources: Arc<Resources>,
        launch: Launch,
        outputs: async_channel::Sender<Output>,
        exited: oneshot::Sender<anyhow::Result<Shutdown>>,
    ) -> std::io::Result<(Self, Worker)> {
        Self::spawn_with(
            resources,
            launch,
            outputs,
            exited,
            Logins::gated(&LOGIN_GATE),
        )
    }

    pub(super) fn spawn_with(
        resources: Arc<Resources>,
        launch: Launch,
        outputs: async_channel::Sender<Output>,
        exited: oneshot::Sender<anyhow::Result<Shutdown>>,
        logins: Logins,
    ) -> std::io::Result<(Self, Worker)> {
        let (inbox, rx) = mpsc::channel();
        let tx = inbox.clone();
        let exit = PlayerExit::default();
        let worker_exit = exit.clone();
        let (running, _) = watch::channel(());
        let worker = Worker::spawn("mira-headless", move || {
            let _span = launch.span.clone().entered();
            let result = run(resources, launch, outputs, logins, tx, &rx, &worker_exit);
            if let Err(error) = &result {
                worker_exit.fail(error);
                tracing::error!(%error, "headless session failed");
            }
            let _ = exited.send(result);
        })?;
        Ok((
            Self {
                inbox,
                exit,
                running: Some(running),
            },
            worker,
        ))
    }

    pub(crate) fn stop(&mut self) {
        if self.running.take().is_some() {
            self.exit.shutdown();
            let _ = self.inbox.send(Msg::Stop);
        }
    }

    pub(crate) fn closing(&self) -> bool {
        self.running.is_none()
    }

    pub(crate) fn until_stop(&self) -> Option<watch::Receiver<()>> {
        self.running.as_ref().map(watch::Sender::subscribe)
    }

    pub(crate) fn script_sender(&self) -> Box<dyn Fn(ToPlayer) + Send> {
        let inbox = self.inbox.clone();
        Box::new(move |message| {
            let _ = inbox.send(Msg::Script(message));
        })
    }

    pub(crate) fn command(&self, command: Command) {
        let _ = self.inbox.send(Msg::Command(command));
    }

    pub(crate) fn sign_in(&self, credentials: Credentials, server: Option<String>) {
        let _ = self.inbox.send(Msg::SignIn {
            credentials,
            server,
        });
    }

    pub(crate) fn relog(&self) {
        let _ = self.inbox.send(Msg::Relog);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    resources: Arc<Resources>,
    launch: Launch,
    outputs: async_channel::Sender<Output>,
    logins: Logins,
    tx: mpsc::Sender<Msg>,
    rx: &mpsc::Receiver<Msg>,
    exit: &PlayerExit,
) -> anyhow::Result<Shutdown> {
    let Launch {
        captured,
        automation,
        profiles,
        armies,
        roster,
        ..
    } = launch;
    let runtime = resources.network.io.handle()?;
    let _entered = runtime.enter();
    let executor = Executor::new(move |task| {
        let _ = tx.send(Msg::Poll(task));
    });
    let shutdown = executor.cancel_on_drop(rx);
    let bridge = Bridge::default();
    let counter_attacks = CounterAttacks::new(automation.game_settings().anti_counter, {
        let bridge = bridge.clone();
        move || bridge.subscribe_unbounded(counter_attack::wants)
    });
    let shared = Rc::new(GameSession {
        bridge: bridge.clone(),
        logins: Rc::new(logins),
        armies,
        roster,
        counter_attacks,
        cooldown: CombatCooldown::default(),
        profiles,
    });
    let (before_dispatch, _world) = session::install_background_tasks(
        &executor,
        &shared,
        &automation,
        captured,
        crate::automation::game_settings::Policy::Protocol,
        move |output| {
            let _ = outputs.try_send(output);
        },
    );
    let protocol = Session::new(
        resources,
        executor.clone(),
        bridge.downgrade(),
        before_dispatch,
    )?;
    protocol.attach(&bridge);
    let mut calls = SessionCalls {
        exit,
        bridge: &bridge,
        scripts: Calls::new(executor.local(), automation.clone()),
    };
    #[cfg(test)]
    let mut polls = 0;
    let result = loop {
        match rx.recv() {
            Ok(Msg::Poll(task)) => {
                #[cfg(test)]
                {
                    polls += 1;
                }
                task.run();
            }
            Ok(Msg::Script(message)) => calls.scripts.handle(message, |call, state| {
                scripting::answer(shared.clone(), state, call)
            }),
            Ok(Msg::Command(command)) => executor.spawn_local(session::run_command(
                bridge.clone(),
                automation.clone(),
                shared.cooldown.clone(),
                command,
            )),
            Ok(Msg::SignIn {
                credentials,
                server,
            }) => shared.logins.request(AuthRequest::SignIn {
                credentials,
                server,
            }),
            Ok(Msg::Relog) => shared.logins.request(AuthRequest::Relog),
            Ok(Msg::Stop) => break Ok(Shutdown),
            Err(error) => break Err(error.into()),
            #[cfg(test)]
            Ok(Msg::Probe(reply)) => {
                let _ = reply.send(polls);
            }
            #[cfg(test)]
            Ok(Msg::Panic) => panic!("session panic"),
        }
    };
    bridge.detach();
    let live = protocol.connection.take().map(|link| link.handle.clone());
    let closing = protocol.closing.take();
    if let Some(handle) = &live {
        handle.close();
    }
    calls.finish(&result);
    drop(shutdown);
    let _ = runtime.block_on(tokio::time::timeout(Duration::from_secs(1), async {
        for handle in [live, closing].into_iter().flatten() {
            handle.closed().await;
        }
    }));
    result
}
