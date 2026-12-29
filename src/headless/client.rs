use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use futures::future::{AbortHandle, abortable};
use mira_protocol::{
    MonMapId, World,
    encode::{Boost, Target},
    session::{ActionError, SessionHandle},
};
use tokio::time::sleep;

use super::{Connection, ProtocolBackend, Result, Session, combat::enemy, world::here};
use crate::bridge::{GameAction, Value};

#[derive(Default)]
pub(super) struct ClientState {
    pub casting: Cell<u8>,
    pub last_load: Cell<Option<i64>>,
    pub bank_open: Cell<bool>,
    pub loading_bank: Cell<bool>,
    pub buying: Cell<bool>,
    pub walk_speed: Cell<u32>,
    pub spawn: RefCell<Option<(String, String)>>,
    pub return_info: RefCell<Option<Value>>,
    locks: [Cell<i64>; GameAction::COUNT],
    engaged: Cell<Option<Target>>,
    attack: Timer,
    respawn: Timer,
    boosts: [Timer; 4],
}

#[derive(Default)]
struct Timer {
    at: Cell<Option<i64>>,
    task: Cell<Option<AbortHandle>>,
}

impl Timer {
    fn cancel(&self) {
        self.at.set(None);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    fn schedule(
        &self,
        session: &Rc<Session>,
        at: i64,
        fire: impl FnOnce(&Rc<Session>, Rc<Connection>) + 'static,
    ) {
        if self.at.get() == Some(at) {
            return;
        }
        self.cancel();
        self.at.set(Some(at));
        let delay = Duration::from_millis(at.saturating_sub(session.now()).max(0) as u64);
        let (timer, cancel) = abortable(sleep(delay));
        self.task.set(Some(cancel));
        let weak = Rc::downgrade(session);
        session.executor.spawn_local(async move {
            if timer.await.is_ok()
                && let Some(session) = weak.upgrade()
                && let Some(link) = session.connection.borrow().clone()
            {
                fire(&session, link);
            }
        });
    }
}

impl ClientState {
    pub fn reset(&self) {
        self.spawn.take();
        self.disengage();
        self.respawn.cancel();
        for timer in &self.boosts {
            timer.cancel();
        }
    }

    pub fn disengage(&self) {
        self.engaged.set(None);
        self.attack.cancel();
    }

    pub fn available(&self, action: GameAction, now: i64) -> bool {
        now >= self.locks[action as usize].get()
    }
}

impl ProtocolBackend<'_> {
    pub(super) fn action(
        &self,
        action: GameAction,
        send: impl FnOnce() -> Result<()>,
    ) -> Result<bool> {
        let link = self.connection()?;
        let now = self.session.now();
        if !link.client.available(action, now) {
            return Ok(false);
        }
        send()?;
        link.client.locks[action as usize].set(now.saturating_add(action.cooldown_ms()));
        Ok(true)
    }

    pub(super) fn send_action(
        &self,
        action: GameAction,
        command: impl AsyncFnOnce(&SessionHandle) -> std::result::Result<(), ActionError> + 'static,
    ) -> Result<bool> {
        self.action(action, || self.send(command))
    }
}

impl Session {
    pub(super) fn observe(self: &Rc<Self>, link: &Rc<Connection>, command: &str) {
        match command {
            "ct" | "cb" | "uotls" | "initUserData" | "initUserDatas" => self.player_changed(link),
            "gtc" | "dungeonMTC" | "resTimed" | "mtcid" => link.client.disengage(),
            "mtls" | "spcs" | "exitArea" | "sAct" | "stu" | "aura-" | "aura--" | "clearAuras" => {
                self.auto_attack(link);
            }
            _ => {}
        }
    }

    fn player_changed(self: &Rc<Self>, link: &Rc<Connection>) {
        let client = &link.client;
        let engaged = client.engaged.get();
        let (died, lost_target) = link.handle.with_world(|w| {
            (
                dead(w),
                engaged.is_some_and(|t| w.target != Some(t) || !enemy(w, t)),
            )
        });
        if died || lost_target {
            client.disengage();
        }
        if died {
            if client.respawn.at.get().is_none() {
                client.respawn.schedule(
                    self,
                    self.now().saturating_add(10_000),
                    |session, link| {
                        if let Some(uid) = link.handle.with_world(|w| w.uid.filter(|_| dead(w))) {
                            session
                                .automatic(async move { link.handle.res_player_timed(uid).await });
                        }
                    },
                );
            }
        } else {
            client.respawn.cancel();
            if client.attack.at.get().is_none() {
                self.auto_attack(link);
            }
        }
    }

    pub(super) fn boost_changed(self: &Rc<Self>, link: &Connection, boost: Boost) {
        let timer = &link.client.boosts[boost as usize];
        let Some(end) = link.handle.with_world(|w| w.boosts.expires_ms(boost)) else {
            timer.cancel();
            return;
        };
        timer.schedule(self, end.saturating_sub(1000), move |session, link| {
            if link.handle.with_world(|w| w.boosts.expires_ms(boost)) == Some(end) {
                session.automatic(async move { link.handle.end_boost(boost).await });
            }
        });
    }

    pub(super) fn respawn_monster(&self, link: &Rc<Connection>, id: MonMapId) {
        let aggressive = link.handle.with_world(|w| {
            w.me()
                .is_some_and(|p| p.vitals.state.is_some_and(|s| s > 0) && !p.vitals.dead())
                && w.room
                    .monsters
                    .get(&id)
                    .is_some_and(|m| m.aggressive && here(w, m))
        });
        if aggressive {
            let link = link.clone();
            self.automatic(async move { link.handle.aggro(&[id]).await });
        }
    }

    fn automatic(
        &self,
        command: impl Future<Output = std::result::Result<(), ActionError>> + 'static,
    ) {
        if let Err(error) = self.submit(command) {
            tracing::debug!(%error, "client action failed");
        }
    }

    pub(super) fn engage(self: &Rc<Self>, link: &Rc<Connection>, target: Target) {
        link.client.engaged.set(Some(target));
        if link.client.casting.get() & 1 == 0 {
            self.auto_attack(link);
        }
    }

    pub(super) fn auto_attack(self: &Rc<Self>, link: &Rc<Connection>) {
        let client = &link.client;
        let Some(target) = client.engaged.get() else {
            return;
        };
        let now = self.now();
        let next = link.handle.with_world(|w| {
            if w.target != Some(target) || dead(w) || !enemy(w, target) {
                return None;
            }
            let skill = w.skills.active.get("aa")?;
            let cd = w.skills.cooldown_ms("aa")?;
            if cd == 0 && skill.last_use_ms.is_some() {
                return None;
            }
            Some(
                skill
                    .last_use_ms
                    .map_or(now, |last| last.saturating_add(cd)),
            )
        });
        let Some(at) = next else {
            client.disengage();
            return;
        };
        if client.casting.get() & 1 != 0 {
            return;
        }
        if at > now {
            client.attack.schedule(self, at, |session, link| {
                link.client.attack.at.set(None);
                session.auto_attack(&link);
            });
            return;
        }
        client.attack.cancel();
        let backend = ProtocolBackend {
            session: self,
            callback: "combat.attackMonster",
        };
        if let Err(error) = backend.cast(0, None, None, false) {
            tracing::debug!(%error, "auto-attack failed");
        }
    }
}

fn dead(w: &World) -> bool {
    w.me().is_some_and(|p| p.vitals.dead())
}
