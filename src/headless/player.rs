use super::{ProtocolBackend, Result, field, list, object, optional, rank};
use crate::{
    bridge::{BridgeError, GameAction, PlayerBackend, PlayersBackend, Value},
    domain::{Readiness, same_name},
};
use mira_protocol::{
    World,
    encode::{self, Boost},
    world::{Aura, Auras, Faction, Player},
};

fn aura_row((seq, aura): (usize, &Aura)) -> Value {
    object([
        field("seq", seq),
        field("name", aura.name.as_str().to_owned()),
        field("value", optional(aura.value)),
        field("stack", aura.stacks()),
        field("category", aura.category.as_str().to_owned()),
        field("icon", aura.icon.as_str().to_owned()),
        field("persistent", aura.persist),
        field("duration", aura.seconds.unwrap_or_default()),
        field("expiresAt", optional(aura.expires_ms())),
    ])
}

pub(super) fn auras(auras: &Auras, now: i64) -> Value {
    list(auras.active(now).enumerate().map(aura_row))
}

pub(super) fn player_row(p: &Player, now: i64) -> Value {
    let v = p.vitals;
    let positioned = (p.x, p.y) != (0, 0);
    object([
        field("hp", optional(v.hp)),
        field("maxHp", optional(v.max_hp)),
        field("state", optional(v.state)),
        field("cell", p.cell.clone()),
        field("afk", p.afk),
        field("level", p.level),
        field("mp", optional(v.mp)),
        field("maxMp", optional(v.max_mp)),
        field("pad", p.pad.clone()),
        field("username", p.name.clone()),
        field("name", p.display_name.clone()),
        field("userId", optional(p.uid.map(|u| u.0))),
        field("x", optional(positioned.then_some(p.x))),
        field("y", optional(positioned.then_some(p.y))),
        field("auras", auras(&p.auras, now)),
    ])
}

pub(super) fn identity(p: &Player) -> [(&'static str, Value); 4] {
    [
        field("strUsername", p.name.clone()),
        field(
            "guild",
            optional(
                p.guild
                    .as_ref()
                    .map(|name| object([field("Name", name.clone())])),
            ),
        ),
        field("intLevel", p.level),
        field("strClassName", p.class.clone()),
    ]
}

fn faction<'a>(w: &'a World, query: &Value) -> Option<&'a Faction> {
    w.inventory.factions.iter().find(|f| match query {
        Value::String(name) => same_name(&f.name, name),
        Value::Number(id) => f.id.0 as f64 == *id,
        _ => false,
    })
}

fn faction_row(f: &Faction) -> Value {
    object([
        field("FactionID", f.id.0),
        field("sName", f.name.clone()),
        field("iRep", f.rep),
        field("iRank", rank(f.rep)),
    ])
}

impl PlayersBackend for ProtocolBackend<'_> {
    fn get_all(&self) -> Result<Value> {
        let now = self.session.now();
        Ok(self.read(|w| list(w.room.players.values().map(|p| player_row(p, now)))))
    }

    fn get(&self, username: String) -> Result<Value> {
        let now = self.session.now();
        Ok(self.read(|w| {
            optional(
                w.room
                    .players
                    .get(&username.to_ascii_lowercase())
                    .map(|p| player_row(p, now)),
            )
        }))
    }
}

impl ProtocolBackend<'_> {
    fn me<T>(&self, f: impl FnOnce(&Player) -> T) -> Option<T> {
        self.read(|w| w.me().map(f))
    }
}

impl PlayerBackend for ProtocolBackend<'_> {
    fn get_acs(&self) -> Result<i32> {
        Ok(self.read(|w| w.coins as i32))
    }

    fn get_gold(&self) -> Result<i32> {
        Ok(self.read(|w| w.gold as i32))
    }

    fn get_char_id(&self) -> Result<i32> {
        Ok(self.read(|w| w.char_id.unwrap_or_default() as i32))
    }

    fn get_user_id(&self) -> Result<i32> {
        Ok(self.read(|w| w.uid.map_or(0, |id| id.0 as i32)))
    }

    fn get_aura(&self, name: String) -> Result<Value> {
        let now = self.session.now();
        Ok(optional(
            self.me(|p| {
                p.auras
                    .active(now)
                    .enumerate()
                    .find(|(_, a)| same_name(a.name.as_str(), &name))
                    .map(aura_row)
            })
            .flatten(),
        ))
    }

    fn has_aura(&self, name: String) -> Result<bool> {
        let now = self.session.now();
        Ok(self
            .me(|p| {
                p.auras
                    .active(now)
                    .any(|a| same_name(a.name.as_str(), &name))
            })
            .unwrap_or(false))
    }

    fn get_auras(&self) -> Result<Value> {
        let now = self.session.now();
        Ok(self
            .me(|p| auras(&p.auras, now))
            .unwrap_or_else(|| Value::List(vec![])))
    }

    fn get_avatar_state(&self) -> Result<Value> {
        Ok(optional(self.me(|p| p.vitals.state).flatten()))
    }

    fn get_cell(&self) -> Result<Option<String>> {
        Ok(self.me(|p| p.cell.clone()))
    }

    fn get_pad(&self) -> Result<Option<String>> {
        Ok(self.me(|p| p.pad.clone()))
    }

    fn get_class_name(&self) -> Result<Option<String>> {
        Ok(self.me(|p| p.class.to_uppercase()))
    }

    fn get_gender(&self) -> Result<Option<String>> {
        Ok(self.me(|p| p.gender.to_uppercase()))
    }

    fn get_data(&self) -> Result<Value> {
        Ok(optional(self.me(|p| object(identity(p)))))
    }

    fn get_faction(&self, query: Value) -> Result<Value> {
        Ok(self.read(|w| optional(faction(w, &query).map(faction_row))))
    }

    fn get_faction_rank(&self, query: Value) -> Result<i32> {
        Ok(self.read(|w| faction(w, &query).map_or(0, |f| rank(f.rep))))
    }

    fn get_faction_rep(&self, query: Value) -> Result<i32> {
        Ok(self.read(|w| faction(w, &query).map_or(0, |f| f.rep as i32)))
    }

    fn get_factions(&self) -> Result<Value> {
        Ok(self.read(|w| {
            optional(
                w.me()
                    .map(|_| list(w.inventory.factions.iter().map(faction_row))),
            )
        }))
    }

    fn get_hp(&self) -> Result<i32> {
        Ok(self.me(|p| p.vitals.hp).flatten().unwrap_or_default() as i32)
    }

    fn get_mp(&self) -> Result<i32> {
        Ok(self.me(|p| p.vitals.mp).flatten().unwrap_or_default() as i32)
    }

    fn get_max_hp(&self) -> Result<i32> {
        Ok(self.me(|p| p.vitals.max_hp).flatten().unwrap_or_default() as i32)
    }

    fn get_max_mp(&self) -> Result<i32> {
        Ok(self.me(|p| p.vitals.max_mp).flatten().unwrap_or_default() as i32)
    }

    fn get_level(&self) -> Result<i32> {
        Ok(self.me(|p| p.level).unwrap_or_default() as i32)
    }

    fn get_map(&self) -> Result<Option<String>> {
        Ok(self.read(|w| w.me().map(|_| w.room.map_name.clone())))
    }

    fn get_position(&self) -> Result<Value> {
        Ok(optional(
            self.me(|p| Value::List(vec![p.x.into(), p.y.into()])),
        ))
    }

    fn get_readiness(&self) -> Result<i32> {
        Ok(self.session.readiness() as i32)
    }

    fn has_avatar(&self) -> Result<bool> {
        Ok(self.read(|w| w.me().is_some()))
    }

    fn is_afk(&self) -> Result<bool> {
        Ok(self.me(|p| p.afk).unwrap_or(false))
    }

    fn is_alive(&self) -> Result<bool> {
        Ok(self
            .me(|p| p.vitals.hp.unwrap_or(0) > 0 && p.vitals.state.unwrap_or_default() != 0)
            .unwrap_or(false))
    }

    fn is_member(&self) -> Result<bool> {
        Ok(self.read(|w| w.me().is_some() && w.member_days >= 0))
    }

    fn is_fully_rested(&self) -> Result<Value> {
        Ok(optional(self.me(|p| {
            let v = p.vitals;
            v.max_hp.unwrap_or(0) > 0
                && v.hp >= v.max_hp
                && v.mp.unwrap_or_default() >= v.max_mp.unwrap_or_default()
        })))
    }

    fn is_in_game_at(&self, cell: Option<String>) -> Result<bool> {
        Ok(self.session.readiness() >= Readiness::InWorld
            && self.me(|p| cell.as_ref() == Some(&p.cell)).unwrap_or(false))
    }

    fn has_active_boost(&self, kind: String) -> Result<bool> {
        let Some((_, boost)) = [
            ("gold", Boost::Gold),
            ("xp", Boost::Experience),
            ("rep", Boost::Reputation),
            ("class", Boost::ClassPoints),
        ]
        .into_iter()
        .find(|(name, _)| kind.contains(name)) else {
            return Ok(false);
        };
        let now = self.session.now();
        Ok(self.read(|w| w.boosts.remaining_ms(boost, now) > 0))
    }

    fn rest(&self) -> Result<bool> {
        if self.me(|p| p.vitals.state) != Some(Some(1)) {
            return Ok(false);
        }
        self.send_action(GameAction::Rest, async |h| h.rest().await)
    }

    fn walk_to(&self, x: i32, y: i32, walk_speed: f64) -> Result<bool> {
        let mut speed = walk_speed as u32;
        if speed == 0 {
            speed = self.connection()?.client.walk_speed.get();
        }
        if speed == 0 {
            speed = 8;
        }
        self.send(async move |h| h.walk(x, y, speed).await)?;
        Ok(true)
    }

    fn jump_local(&self, cell: String, pad: String) -> Result<()> {
        let link = self.connection()?;
        link.handle
            .jump_local(&cell, &pad)
            .map_err(|e| self.error(e))?;
        link.client.disengage();
        Ok(())
    }

    fn jump(&self, cell: String, pad: String) -> Result<()> {
        if cell.is_empty() {
            return Ok(());
        }
        let room = self
            .read(|w| w.room.id)
            .ok_or(BridgeError::NotReady(self.callback))?;
        self.packet(encode::move_to_cell(room, &cell, &pad).map_err(|e| self.error(e))?)
    }

    fn join_map(&self, map: String, cell: String, pad: String) -> Result<()> {
        if map.is_empty() {
            return Ok(());
        }
        let (room, user) = self.read(|w| (w.room.id, w.username.clone()));
        let room = room.ok_or(BridgeError::NotReady(self.callback))?;
        let packet =
            encode::transfer_to(room, &user, &map, &cell, &pad).map_err(|e| self.error(e))?;
        if !self.action(GameAction::Tfer, || self.packet(packet))? {
            return Ok(());
        }
        self.connection()?.client.return_info.replace(Some(object([
            field("strMap", map),
            field("strCell", cell),
            field("strPad", pad),
        ])));
        Ok(())
    }

    fn go_to_player(&self, name: String) -> Result<Option<String>> {
        if name.is_empty() {
            return Ok(None);
        }
        let dest = self.read(|w| {
            w.room
                .players
                .get(&name.to_ascii_lowercase())
                .filter(|p| p.uid != w.uid)
                .map(|p| p.cell.clone())
        });
        self.packet(encode::goto(&name).map_err(|e| self.error(e))?)?;
        Ok(dest)
    }
}
