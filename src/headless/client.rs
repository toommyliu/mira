use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use futures::future::{AbortHandle, abortable};
use mira_protocol::{
    AreaId, MonMapId, World,
    encode::{AUTO_ATTACK_SLOT, Boost, Target},
    session::{ActionError, SessionHandle},
    wire::XtMessage,
    world::Room,
};
use tokio::time::sleep;

use super::{
    Connection, ProtocolBackend, Result, Session,
    combat::{AUTO_ATTACK, disabling_auras, enemy},
    world::here,
};
use crate::bridge::GameAction;

#[derive(Default)]
pub(super) struct ClientState {
    pub casting: Cell<u8>,
    pub engaged: Cell<Option<Target>>,
    pub last_load: Cell<Option<i64>>,
    pub bank_open: Cell<bool>,
    pub loading_bank: Cell<bool>,
    pub buying: Cell<bool>,
    pub room: Cell<Option<AreaId>>,
    pub spawn: RefCell<Option<(String, String)>>,
    locks: [Cell<i64>; GameAction::COUNT],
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

enum Combat {
    Dead,
    Idle,
    Waiting,
    AttackAt(i64),
}

impl ClientState {
    pub fn reset_area(&self) {
        self.spawn.take();
        self.disengage();
        self.respawn.cancel();
    }

    pub fn reset(&self) {
        self.room.set(None);
        self.reset_area();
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

    fn start_lock(&self, action: GameAction, now: i64) {
        self.locks[action as usize].set(now.saturating_add(action.cooldown_ms()));
    }

    pub(super) fn lock_started(&self, action: GameAction) -> i64 {
        match self.locks[action as usize].get() {
            0 => 0,
            until => until - action.cooldown_ms(),
        }
    }

    fn combat(&self, w: &World, now: i64) -> Combat {
        let Some(me) = w.me() else {
            return Combat::Idle;
        };
        if me.vitals.dead() {
            return Combat::Dead;
        }
        let Some(target) = self.engaged.get() else {
            return Combat::Idle;
        };
        if w.target != Some(target) || !enemy(w, target) {
            return Combat::Idle;
        }
        if self.casting.get() & (1 << AUTO_ATTACK) != 0 {
            return Combat::Waiting;
        }
        let Some(skill) = w.skills.active.get(AUTO_ATTACK_SLOT) else {
            return Combat::Waiting;
        };
        let mut at = now;
        if let Some(last) = skill.last_use_ms {
            let Some(cd) = w.skills.cooldown_ms(AUTO_ATTACK_SLOT).filter(|cd| *cd > 0) else {
                return Combat::Waiting;
            };
            at = last.saturating_add(cd);
        }
        for aura in disabling_auras(me, now) {
            let Some(end) = aura.expires_ms() else {
                return Combat::Waiting;
            };
            at = at.max(end);
        }
        Combat::AttackAt(at)
    }
}

impl ProtocolBackend<'_> {
    pub(super) fn server_move(&self, link: &Connection, xt: &XtMessage<'_>) -> Result<()> {
        let Some(room) = link.client.room.get() else {
            return Ok(());
        };
        let (expected, spawn) = match xt.cell_and_pad() {
            Some(dest) => (dest, None),
            None if xt.cmd == "resTimed" => {
                (Room::DEFAULT_SPAWN, link.client.spawn.borrow().clone())
            }
            None => return Ok(()),
        };
        let (cell, pad) = spawn
            .as_ref()
            .map_or(expected, |(cell, pad)| (cell.as_str(), pad.as_str()));
        let current = link.handle.with_world(|w| {
            w.room.id == Some(room)
                && w.me()
                    .is_some_and(|me| (me.cell.as_str(), me.pad.as_str()) == expected)
                && !w.room.locked(cell)
        });
        if !current {
            return Ok(());
        }
        if spawn.is_some() {
            link.handle
                .jump_local(cell, pad)
                .map_err(|e| self.error(e))?;
        }
        self.move_to_cell(cell, pad)
    }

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
        link.client.start_lock(action, now);
        Ok(true)
    }

    pub(super) fn send_action(
        &self,
        action: GameAction,
        command: impl AsyncFnOnce(&SessionHandle) -> std::result::Result<(), ActionError> + 'static,
    ) -> Result<bool> {
        self.action(action, || self.send(command))
    }

    pub(super) fn update_combat(&self, link: &Rc<Connection>) -> Result<()> {
        let client = &link.client;
        let now = self.session.now();
        let state = link.handle.with_world(|w| client.combat(w, now));
        if !matches!(state, Combat::Dead) {
            client.respawn.cancel();
        }
        match state {
            Combat::Dead => {
                client.disengage();
                if client.respawn.at.get().is_none() {
                    client.respawn.schedule(
                        self.session,
                        now.saturating_add(10_000),
                        Session::respawn_player,
                    );
                }
            }
            Combat::Idle => client.disengage(),
            Combat::Waiting => client.attack.cancel(),
            Combat::AttackAt(at) if at > now => {
                client.attack.schedule(self.session, at, |session, link| {
                    link.client.attack.at.set(None);
                    session.auto_attack(&link);
                });
            }
            Combat::AttackAt(_) => {
                client.attack.cancel();
                if let Err(error) = self.cast(AUTO_ATTACK, None, None, false) {
                    client.disengage();
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn observe(self: &Rc<Self>, link: &Rc<Connection>, command: &str) {
        match command {
            "ct" | "cb" | "uotls" | "initUserData" | "initUserDatas" => self.player_changed(link),
            "dungeonMTC" | "mtcid" => link.client.disengage(),
            "mtls" | "spcs" | "exitArea" | "sAct" | "stu" | "aura+" | "aura++" | "aura-"
            | "aura--" | "clearAuras" => {
                self.auto_attack(link);
            }
            _ => {}
        }
    }

    fn player_changed(self: &Rc<Self>, link: &Rc<Connection>) {
        let backend = ProtocolBackend {
            session: self,
            callback: "combat.attackMonster",
        };
        if let Err(error) = backend.update_combat(link) {
            tracing::debug!(%error, "auto-attack failed");
        }
    }

    pub(super) fn auto_attack(self: &Rc<Self>, link: &Rc<Connection>) {
        if link.client.engaged.get().is_some() {
            self.player_changed(link);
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

    fn respawn_player(self: &Rc<Self>, link: Rc<Connection>) {
        let uid = link
            .handle
            .with_world(|w| w.uid.filter(|_| w.me().is_some_and(|p| p.vitals.dead())));
        if let Some(uid) = uid {
            self.automatic(async move { link.handle.res_player_timed(uid).await });
        }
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
}
