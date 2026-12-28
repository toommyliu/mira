use super::{BridgeError, Client, GameState, Instant, MapState, Phase, Value, maps};
use crate::bridge::{GameAction, paths};
use mira_protocol::model::auth::{Readiness, Server};

fn server_row(server: &Server) -> serde_json::Value {
    let (host, port) = server
        .address
        .as_ref()
        .map_or(("", 0), |(host, port)| (host.as_str(), *port));
    serde_json::json!({
        "sName": server.name, "sIP": host, "iPort": port,
        "bOnline": server.online, "iCount": server.players, "iMax": server.capacity,
        "bUpg": server.members, "iLevel": server.level, "iChat": server.chat, "sLang":server.language
    })
}

impl Client {
    pub(crate) fn readiness(&self) -> Readiness {
        if !self.phase.connected() {
            Readiness::Offline
        } else if !matches!(self.map, MapState::Entered) {
            Readiness::Connected
        } else {
            match self.phase {
                Phase::Ready => Readiness::Ready,
                Phase::Inventory => Readiness::InWorld,
                _ => Readiness::Connected,
            }
        }
    }

    pub(crate) fn call(
        &mut self,
        game: &mut GameState,
        callback: &'static str,
        args: &[Value],
    ) -> Option<Result<Value, BridgeError>> {
        let kicked = || self.kicked.filter(|at| *at > Instant::now());
        let can_act = || self.readiness() == Readiness::Ready && game.world.area().is_some();
        let json_string = |value: Option<&str>| {
            value.map_or(Value::Null, |s| {
                Value::String(serde_json::to_string(s).unwrap())
            })
        };
        let reply = match (callback, args) {
            ("auth.login", [Value::String(username), Value::String(password)]) => {
                if self.phase.connected() {
                    return Some(Err(BridgeError::Native(
                        "Sign out before starting another login.".into(),
                    )));
                }
                self.login(username.clone(), password.clone());
                Value::Undefined
            }
            ("auth.connectTo", [Value::String(name)]) => self.connect(name),
            ("auth.isLoggedIn", []) => Value::Bool(self.phase.connected()),
            ("auth.isTemporarilyKicked", []) => Value::Bool(kicked().is_some()),
            ("auth.logout", []) => {
                let connected = self.phase.connected();
                self.stop();
                if connected {
                    self.connection("OnConnectionLost");
                }
                Value::Undefined
            }
            ("player.getReadiness", []) => {
                if let MapState::Failed(error) = &self.map {
                    return Some(Err(error.clone()));
                }
                Value::Number(f64::from(self.readiness() as u8))
            }
            ("world.isLoaded", []) => Value::Bool(self.readiness() >= Readiness::InWorld),
            ("world.reload", []) => return Some(self.reload_map(game).map(|()| Value::Undefined)),
            ("flash.callGameFunction0", [Value::String(key)]) if key == paths::RELOAD_MAP => {
                return Some(self.reload_map(game).map(|()| Value::Null));
            }
            ("world.isActionAvailable", [Value::String(action)]) => {
                Value::Bool(GameAction::named(action).is_some_and(|action| {
                    (self.readiness() >= Readiness::InWorld
                        || (action == GameAction::Tfer && self.failed_map()))
                        && self.io.deadline(action).is_none()
                }))
            }
            ("skua.isLoggedIn", []) => Value::String(self.phase.connected().to_string()),
            ("skua.isKicked", []) => Value::String(kicked().is_some().to_string()),
            ("skua.isPlayerLoaded", []) => Value::Bool(self.readiness() == Readiness::Ready),
            ("skua.mapLoaded", []) => Value::Bool(self.readiness() >= Readiness::InWorld),
            ("skua.mapTitle", []) => {
                if self.readiness() >= Readiness::InWorld {
                    Value::String(game.world.area_name.clone())
                } else {
                    Value::Null
                }
            }
            ("flash.getConnMcText", []) => Value::Null,
            // Scripts can request a relogin through the tab without handling its password.
            ("flash.getGameObjectS", [Value::String(key)]) if key == paths::PASSWORD => Value::Null,
            ("flash.getGameObjectS", [Value::String(key)]) if key == paths::USERNAME => {
                json_string(
                    self.account
                        .as_ref()
                        .map(|a| a.credentials.username.as_str()),
                )
            }
            ("flash.getGameObjectS", [Value::String(key)]) if key == paths::SERVER_HOST => {
                let host = self
                    .account
                    .as_ref()
                    .and_then(|account| account.host(self.server.as_deref()?));
                json_string(host)
            }
            ("flash.getGameObject", [Value::String(key)])
                if key.starts_with(paths::ACTION_LOCKS) =>
            {
                let action = GameAction::named(key.strip_prefix(paths::ACTION_LOCKS)?)?;
                if self.phase.connected() {
                    let cd = super::transport::cooldown(action);
                    let ts = self.io.deadline(action).map_or(0, |until| {
                        let elapsed = Instant::now().saturating_duration_since(until - cd);
                        chrono::Utc::now().timestamp_millis() - elapsed.as_millis() as i64
                    });
                    Value::String(serde_json::json!({"ts": ts, "cd": cd.as_millis()}).to_string())
                } else {
                    Value::Null
                }
            }
            ("flash.callGameFunction0", [Value::String(key)]) if key == paths::IS_MY_HOUSE => {
                Value::String(super::preferences::own_house(&game.world).to_string())
            }
            ("flash.isNull", [Value::String(key)]) if key == paths::RETURN_INFO => {
                Value::Bool(true)
            }
            ("flash.getGameObject", [Value::String(key)]) if key == paths::MAP_LOADING => {
                Value::String(matches!(self.map, MapState::Loading { .. }).to_string())
            }
            ("flash.getGameObject", [Value::String(key)]) if key == paths::WALK_SPEED => {
                Value::String(self.walk_speed.to_string())
            }
            ("settings.setWalkSpeed", [Value::Number(speed)]) => {
                self.set_walk_speed(*speed as u32);
                Value::Undefined
            }
            ("flash.setGameObject", [Value::String(key), Value::Number(speed)])
                if key == paths::WALK_SPEED =>
            {
                self.set_walk_speed(*speed as u32);
                Value::Undefined
            }
            ("flash.getGameObject", [Value::String(key)]) if key == paths::SERVER_NAME => {
                json_string(self.server.as_deref())
            }
            ("flash.getGameObject", [Value::String(key)]) if key == paths::KICK_SECONDS => kicked()
                .map_or(Value::Null, |at| {
                    Value::String(
                        at.saturating_duration_since(Instant::now())
                            .as_secs_f64()
                            .to_string(),
                    )
                }),
            ("flash.isNull", [Value::String(key)]) if key == paths::SERVER_LIST => {
                Value::Bool(self.phase != Phase::Selection)
            }
            ("flash.getGameObject", [Value::String(key)]) if key == paths::SERVER_DIRECTORY => {
                let servers: Vec<_> = self
                    .account
                    .iter()
                    .flat_map(|a| &a.servers)
                    .map(server_row)
                    .collect();
                Value::String(serde_json::Value::Array(servers).to_string())
            }
            ("flash.callGameFunction", [Value::String(function), Value::String(packet)])
                if function == paths::SEND_STRING =>
            {
                return Some(self.send(packet.clone()).map(|_| Value::Null));
            }
            ("flash.setServerPacketLines", [Value::Bool(capture)]) => {
                self.io.capture = *capture;
                Value::Undefined
            }
            ("quests.load", _) if self.io.deadline(GameAction::GetQuests).is_some() => {
                Value::String("wait".into())
            }
            ("quests.completeMax", _)
                if self.io.deadline(GameAction::TryQuestComplete).is_some() =>
            {
                Value::String("blocked".into())
            }
            ("quests.complete", _) if self.io.deadline(GameAction::TryQuestComplete).is_some() => {
                Value::Bool(false)
            }
            ("quests.accept", _) if self.io.deadline(GameAction::AcceptQuest).is_some() => {
                Value::Bool(false)
            }
            ("flash.callGameFunction", [Value::String(function), _, _, Value::Bool(false), _])
                if function == paths::TRY_QUEST_COMPLETE
                    && (!can_act() || self.io.deadline(GameAction::TryQuestComplete).is_some()) =>
            {
                Value::from("null")
            }
            ("flash.callGameFunction", [Value::String(function), _])
                if function == paths::ABANDON_QUEST && !can_act() =>
            {
                Value::from("null")
            }
            ("shops.buy", _) if self.io.deadline(GameAction::BuyItem).is_some() => {
                Value::Bool(false)
            }
            ("flash.callGameFunction", [Value::String(function), _])
                if function == paths::BUY_ITEM_WITH_QUANTITY
                    && (!can_act()
                        || !game.inventory.loaded()
                        || self.io.deadline(GameAction::BuyItem).is_some()) =>
            {
                Value::from("null")
            }
            ("inventory.wear", _) if self.io.deadline(GameAction::WearItem).is_some() => {
                Value::Bool(false)
            }
            ("drops.accept", _) if !game.inventory.loaded() => Value::Number(0.0),
            ("skua.rejectExcept", _) if !game.inventory.loaded() => Value::String("false".into()),
            (
                "inventory.equip" | "inventory.unequip" | "inventory.wear" | "inventory.use"
                | "bank.deposit" | "bank.withdraw" | "bank.swap" | "drops.reject" | "shops.buy",
                _,
            ) if !game.inventory.loaded() => Value::Bool(false),
            ("quests.load" | "quests.completeMax", _) if game.world.area().is_none() => {
                Value::String("blocked".into())
            }
            (
                "quests.accept"
                | "quests.abandon"
                | "quests.complete"
                | "quests.fakeComplete"
                | "shops.close",
                _,
            ) if game.world.area().is_none() => Value::Bool(false),
            ("shops.load", _) if game.world.area().is_none() => Value::Undefined,
            // The shared bank operation loads the items first. Lite has no popup.
            ("bank.open" | "bank.isOpen", []) => Value::Bool(false),
            ("bank.isLoaded", []) => Value::Bool(game.inventory.bank_loaded()),
            ("bank.loadItems", []) => return Some(self.load_bank(game).map(|_| Value::Undefined)),
            _ => {
                if let Some(value) =
                    super::preferences::apply(self.house_replay.as_ref(), callback, args)
                {
                    return Some(Ok(value));
                }
                if let Some(value) = maps::read(&game.world, self.readiness(), callback, args) {
                    if let MapState::Failed(error) = &self.map {
                        return Some(Err(error.clone()));
                    }
                    return Some(value);
                }
                let previous = self.combat.deadline();
                let result = self.combat.call(&mut game.world, callback, args, |packet| {
                    self.io.send(packet)
                });
                if previous != self.combat.deadline() {
                    self.rearm.notify_one();
                }
                return result;
            }
        };
        Some(Ok(reply))
    }
}
