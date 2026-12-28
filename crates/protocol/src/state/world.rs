mod auras;
mod character;
#[cfg(test)]
mod tests;

use std::{collections::HashMap, sync::Arc, time::Instant};

use serde_json::Value;

use crate::{
    AreaId, EntityId, EquipmentSlot, MonMapId, MonsterId,
    diagnostic::RowErrors,
    flex,
    map::MapFile,
    packet::world::{DUNGEON_MOVE, dungeon_move, map_name},
};
pub use auras::{AppliedAura, Auras, HudAura};
pub use character::{Character, SkillDefinition, SkillTarget};

pub fn observes(cmd: &str) -> bool {
    handler(cmd).is_some()
}

type Handler = fn(&mut World, &str, &Value, Instant);

fn handler(cmd: &str) -> Option<Handler> {
    Some(match cmd {
        "moveToArea" => |world, _, body, now| world.arrive(body, now),
        "initUserData" => |world, _, body, now| {
            if let Err(reason) = world.init_player(body, now) {
                crate::diagnostic::body("initUserData", reason, body);
            }
        },
        "initUserDatas" => |world, _, body, now| {
            let mut errors = RowErrors::new("initUserDatas");
            for (index, entry) in rows(&body["a"]).iter().enumerate() {
                if let Err(reason) = world.init_player(entry, now) {
                    errors.record(format_args!("{reason} at a[{index}]"), entry);
                }
            }
        },
        "exitArea" => |world, _, body, _| {
            if let Some(id) = int(&body[2]) {
                world.leave_player(EntityId(id));
            }
        },
        DUNGEON_MOVE => |world, _, body, _| {
            if let Some((cell, pad)) = dungeon_move(body) {
                world.move_to_cell(cell, pad);
            }
        },
        "uotls" => |world, _, body, _| {
            let (name, patch) = if body.is_array() {
                (&body[2], &body[3])
            } else {
                (&body["unm"], &body["o"])
            };
            if let Some(name) = name.as_str() {
                world.update_player(name, patch);
            }
        },
        "mtls" => |world, _, body, _| {
            world.monster_deaths.clear();
            let (id, patch) = if body.is_array() {
                (&body[2], &body[3])
            } else {
                (&body["id"], &body["o"])
            };
            if let Some(id) = int(id) {
                world.update_monster(MonMapId(id), patch);
            }
        },
        "ct" | "cb" => |world, _, body, now| {
            world.monster_deaths.clear();
            if let Some(monsters) = body["m"].as_object() {
                for (key, patch) in monsters {
                    if let Ok(id) = key.parse() {
                        world.update_monster(MonMapId(id), patch);
                    }
                }
            }
            if let Some(players) = body["p"].as_object() {
                for (name, patch) in players {
                    world.update_player(name, patch);
                }
            }
            for event in rows(&body["a"]) {
                if let Some(cmd) = event["cmd"].as_str() {
                    world.aura(cmd, event, now);
                }
            }
        },
        "spcs" => |world, _, body, _| {
            if let (Some(id), Some(kind)) = (int(&body[2]), int(&body[3])) {
                world.replace_monster(MonMapId(id), MonsterId(kind));
            }
        },
        "respawnMon" => |world, _, body, _| {
            for id in respawn_ids(body) {
                if let Some(&at) = world.by_id.get(&id) {
                    let monster = &mut world.monsters[at];
                    if monster.vitals.dead() {
                        monster.vitals.state = Some(1);
                        monster.vitals.hp = monster.vitals.max_hp;
                        monster.auras = Auras::default();
                    }
                }
            }
        },
        "auSnap" => |world, _, body, now| {
            if let Some(name) = body["unm"].as_str()
                && body["au"].is_array()
                && let Some(p) = world
                    .me
                    .iter_mut()
                    .chain(&mut world.others)
                    .find(|p| p.named(name))
            {
                p.auras.seed(&body["au"], now, &mut world.aura_seq);
            }
        },
        "aura+" | "aura++" | "aura=" | "aura-" | "aura--" | "aura+p" => World::aura,
        "clearAuras" => |world, _, _, _| {
            if let Some(me) = &mut world.me {
                me.auras.clear_temporary();
            }
        },
        "equipItem" | "unequipItem" => |world, cmd, body, _| {
            if body["strES"] == EquipmentSlot::PET.0
                && !super::inventory::failed(body)
                && world
                    .player_id()
                    .is_some_and(|me| int(&body["uid"]) == Some(me.0))
            {
                let meta = if cmd == "equipItem" {
                    body["sMeta"].as_str()
                } else {
                    None
                };
                meta.unwrap_or_default()
                    .clone_into(&mut world.character.pet);
            }
        },
        "updateClass" => |world, cmd, body, now| {
            if let Some(id) = int(&body["uid"]).map(EntityId) {
                if let Some(p) = world.player_mut(id)
                    && let Some(class) = body["sClassName"].as_str()
                {
                    class.clone_into(&mut p.class);
                }
                if Some(id) == world.player_id() {
                    if let Some(me) = &mut world.me {
                        me.auras.passive.clear();
                    }
                    world.character.update(cmd, body, now);
                }
            }
        },
        "levelUp" => |world, cmd, body, now| {
            world.character.update(cmd, body, now);
            if let Some(me) = &mut world.me {
                me.level = int(&body["intLevel"]).or(me.level);
            }
        },
        "warning" => |world, _, _, _| world.requested = None,
        "stu" | "sAct" | "seia" | "balance" | "sellItem" | "enhanceItemShop" | "addGoldExp"
        | "xpboost" | "gboost" | "cpboost" | "repboost" => {
            |world, cmd, body, now| world.character.update(cmd, body, now)
        }
        _ => return None,
    })
}

#[derive(Debug, Default)]
pub struct World {
    area: Option<AreaId>,
    pub area_name: String,
    pub map: String,
    pub map_file: Option<MapFile>,
    pub house: Option<String>,
    pub pvp: bool,
    requested: Option<Transfer>,
    has_landing: bool,
    me: Option<Player>,
    others: Vec<Player>,
    definitions: HashMap<MonsterId, Arc<MonsterDefinition>>,
    monsters: Vec<MonsterSpawn>,
    by_id: HashMap<MonMapId, usize>,
    monster_deaths: Vec<MonMapId>,
    kill_locks: Vec<(String, i64)>,
    kills: i64,
    aura_seq: u64,
    pub character: Character,
    pub target: Option<MonMapId>,
}

#[derive(Debug)]
struct Transfer {
    area: String,
    cell: String,
    pad: String,
    previous: Option<String>,
}

#[derive(Debug)]
pub struct Player {
    pub id: EntityId,
    pub username: String,
    pub name: String,
    pub cell: String,
    pub pad: String,
    pub position: Option<(i32, i32)>,
    pub level: Option<i32>,
    pub class: String,
    pub afk: bool,
    pub vitals: Vitals,
    pub auras: Auras,
    fetched: bool,
}

#[derive(Debug)]
pub struct MonsterDefinition {
    pub id: MonsterId,
    pub name: String,
    pub race: String,
    pub file: String,
    level: i32,
    max_hp: Option<i32>,
    max_mp: Option<i32>,
}

impl MonsterDefinition {
    fn new(id: MonsterId, row: &Value) -> Arc<Self> {
        Arc::new(Self {
            id,
            name: row["strMonName"].as_str().unwrap_or_default().into(),
            race: row["sRace"].as_str().unwrap_or_default().into(),
            file: row["strMonFileName"].as_str().unwrap_or_default().into(),
            level: int(&row["iLvl"]).unwrap_or(0),
            max_hp: int(&row["intHPMax"]),
            max_mp: int(&row["intMPMax"]),
        })
    }
}

#[derive(Debug)]
pub struct MonsterSpawn {
    pub id: MonMapId,
    pub definition: Arc<MonsterDefinition>,
    pub cell: String,
    pub level: i32,
    pub aggressive: bool,
    pub vitals: Vitals,
    pub auras: Auras,
}

pub use crate::model::combat::Vitals;

impl Vitals {
    // The room leaf can already contain newer combat data by the time the
    // character details arrive.
    fn fill_missing(&mut self, data: &Value) {
        self.hp = self.hp.or_else(|| int(&data["intHP"]));
        self.max_hp = self.max_hp.or_else(|| int(&data["intHPMax"]));
        self.mp = self.mp.or_else(|| int(&data["intMP"]));
        self.max_mp = self.max_mp.or_else(|| int(&data["intMPMax"]));
        self.state = self.state.or_else(|| int(&data["intState"]));
    }

    fn update(&mut self, field: &str, value: Scalar<'_>) {
        let to = match field {
            "intHP" => &mut self.hp,
            "intHPMax" => &mut self.max_hp,
            "intMP" => &mut self.mp,
            "intMPMax" => &mut self.max_mp,
            "intState" => &mut self.state,
            _ => return,
        };
        if let Some(n) = value.int() {
            *to = Some(n);
        }
    }
}

enum Scalar<'a> {
    Text(&'a str),
    Number(i32),
    Flag(bool),
}

impl<'a> Scalar<'a> {
    fn int(&self) -> Option<i32> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Text(s) => s.parse().ok(),
            Self::Flag(_) => None,
        }
    }

    fn text(&self) -> Option<&'a str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    fn flag(&self) -> Option<bool> {
        match self {
            Self::Flag(b) => Some(*b),
            Self::Text("false" | "0") | Self::Number(0) => Some(false),
            Self::Text("true" | "1") | Self::Number(1) => Some(true),
            _ => None,
        }
    }
}

fn fields(row: &Value, mut write: impl FnMut(&str, Scalar<'_>)) {
    match row {
        Value::Object(fields) => {
            for (field, value) in fields {
                match value {
                    Value::String(text) => write(field, Scalar::Text(text)),
                    Value::Bool(flag) => write(field, Scalar::Flag(*flag)),
                    Value::Number(_) => {
                        if let Some(n) = int(value) {
                            write(field, Scalar::Number(n));
                        }
                    }
                    _ => {}
                }
            }
        }
        Value::String(text) => {
            for (key, value) in text.split(',').filter_map(|pair| pair.split_once(':')) {
                write(key, Scalar::Text(value));
            }
        }
        _ => {}
    }
}

fn int<T: TryFrom<i64>>(value: &Value) -> Option<T> {
    let number = match value {
        Value::Number(n) => n.as_i64().or_else(|| flex::int(value).ok())?,
        Value::String(s) => s.parse().ok()?,
        _ => return None,
    };
    T::try_from(number).ok()
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A room above 99,999 asks the server to choose a random room.
pub fn transfer_target(area: &str) -> (&str, Option<u32>) {
    if let Some((map, room)) = area.rsplit_once('-')
        && !map.is_empty()
        && let Ok(room) = room.parse::<u32>()
    {
        (map, (room <= 99_999).then_some(room))
    } else {
        (area, None)
    }
}

impl Player {
    fn new(id: EntityId, name: &str) -> Self {
        Self {
            id,
            username: name.into(),
            name: name.into(),
            cell: String::new(),
            pad: String::new(),
            position: None,
            level: None,
            class: String::new(),
            afk: false,
            vitals: Vitals::default(),
            auras: Auras::default(),
            fetched: false,
        }
    }

    fn named(&self, name: &str) -> bool {
        self.username.eq_ignore_ascii_case(name) || self.name.eq_ignore_ascii_case(name)
    }

    fn update(&mut self, row: &Value) {
        let (mut x, mut y) = (None, None);
        fields(row, |key, value| match (key, value.text()) {
            ("strFrame", Some(cell)) if cell != self.cell => {
                cell.clone_into(&mut self.cell);
                self.position = None;
            }
            ("strPad", Some(pad)) => pad.clone_into(&mut self.pad),
            ("uoName", Some(name)) => name.clone_into(&mut self.name),
            ("strUsername", Some(name)) => name.clone_into(&mut self.username),
            ("strClassName", Some(class)) => class.clone_into(&mut self.class),
            ("tx", _) => x = value.int(),
            ("ty", _) => y = value.int(),
            ("intLevel", _) => self.level = value.int().or(self.level),
            ("afk", _) => self.afk = value.flag().unwrap_or(self.afk),
            _ => self.vitals.update(key, value),
        });
        if let (Some(x), Some(y)) = (x, y) {
            self.position = ((x, y) != (0, 0)).then_some((x, y));
        }
    }
}

impl MonsterSpawn {
    pub fn alive(&self) -> bool {
        self.vitals.alive()
    }

    fn update(&mut self, row: &Value) {
        let was_dead = self.vitals.dead();
        let mut state = None;
        let mut hp = None;
        fields(row, |key, value| {
            match key {
                "intState" => state = value.int(),
                "intHP" => hp = value.int(),
                _ => {}
            }
            self.vitals.update(key, value);
        });
        if was_dead && state == Some(1) && hp.is_none() {
            self.vitals.hp = self.vitals.max_hp;
        }
        if self.vitals.dead() || state == Some(1) {
            self.auras = Auras::default();
        }
    }
}

impl World {
    pub fn identify(&mut self, id: EntityId, name: &str) {
        if self.player_id() == Some(id) {
            return;
        }
        if self.me.is_some() {
            *self = Self::default();
        }
        self.me = Some(match self.others.iter().position(|p| p.id == id) {
            Some(at) => self.others.remove(at),
            None => Player::new(id, name),
        });
    }

    pub fn area(&self) -> Option<AreaId> {
        self.area
    }

    pub fn player_id(&self) -> Option<EntityId> {
        Some(self.me()?.id)
    }

    pub fn char_id(&self) -> Option<i64> {
        self.character.char_id
    }

    pub fn me(&self) -> Option<&Player> {
        self.me.as_ref()
    }

    pub fn alive(&self) -> bool {
        self.me().is_some_and(|me| me.vitals.alive())
    }

    pub fn playing(&self) -> bool {
        matches!(self.me().and_then(|me| me.vitals.state), Some(1 | 2))
    }

    pub fn dead(&self) -> bool {
        self.me().is_some_and(|me| me.vitals.dead())
    }

    pub fn players(&self) -> impl Iterator<Item = &Player> {
        self.me.iter().chain(&self.others)
    }

    pub fn player_named(&self, name: &str) -> Option<&Player> {
        self.players().find(|p| p.named(name))
    }

    fn player_mut(&mut self, id: EntityId) -> Option<&mut Player> {
        self.me
            .iter_mut()
            .chain(&mut self.others)
            .find(|p| p.id == id)
    }

    pub fn enter_player(&mut self, id: EntityId, name: &str) {
        if self.player_mut(id).is_none() {
            self.others.push(Player::new(id, name));
        }
    }

    pub fn leave_player(&mut self, id: EntityId) {
        self.others.retain(|p| p.id != id);
    }

    pub fn unfetched_cellmates(&mut self) -> Vec<EntityId> {
        let Some(me) = &self.me else {
            return Vec::new();
        };
        self.others
            .iter_mut()
            .filter(|p| !p.fetched && p.cell == me.cell)
            .map(|p| {
                p.fetched = true;
                p.id
            })
            .collect()
    }

    pub fn monsters(&self) -> &[MonsterSpawn] {
        &self.monsters
    }

    pub fn monster(&self, id: MonMapId) -> Option<&MonsterSpawn> {
        self.monsters.get(*self.by_id.get(&id)?)
    }

    /// Monsters that went from alive to dead in the latest ct, cb or mtls update.
    pub fn monster_deaths(&self) -> &[MonMapId] {
        &self.monster_deaths
    }

    pub fn here(&self, cell: &str) -> bool {
        self.me()
            .is_some_and(|me| me.cell.eq_ignore_ascii_case(cell))
    }

    pub fn target(&self) -> Option<&MonsterSpawn> {
        self.monster(self.target?)
            .filter(|m| m.alive() && self.here(&m.cell))
    }

    pub fn location(&self) -> Option<(&str, &str, &str)> {
        let me = self.me()?;
        self.area?;
        Some((&self.map, &me.cell, &me.pad))
    }

    /// A walk supplies exact coordinates. Until then the current pad is the
    /// best position available without placing an avatar on the stage.
    pub fn position(&self, player: &Player) -> Option<(i32, i32)> {
        player.position.or_else(|| {
            if !self.here(&player.cell) || player.pad.eq_ignore_ascii_case("none") {
                return None;
            }
            let cell = self.map_file.as_ref()?.cell(&player.cell)?;
            let pad = cell.pad(&player.pad)?;
            Some((pad.x, pad.y))
        })
    }

    pub fn request_transfer(&mut self, map: &str, cell: &str, pad: &str) {
        self.requested = Some(Transfer {
            area: map.into(),
            cell: cell.into(),
            pad: pad.into(),
            previous: self.requested.take().map(|request| request.area),
        });
    }

    /// The server supplied a usable local cell and pad, possibly across room updates.
    pub fn has_landing(&self) -> bool {
        self.area.is_some() && self.has_landing
    }

    fn matches_transfer(&self, area: &str) -> bool {
        let (map, room) = transfer_target(area);
        map.eq_ignore_ascii_case(&self.map)
            && room.is_none_or(|room| transfer_target(&self.area_name).1 == Some(room))
    }

    fn land_transfer(&mut self, body: &Value) {
        let Some(mut request) = self.requested.take() else {
            return;
        };
        if !self.matches_transfer(&request.area) {
            // A canceled transfer can arrive after a new request. Only that reply
            // leaves the new landing pending. A redirect ends the request.
            if let Some(previous) = request.previous.take()
                && self.matches_transfer(&previous)
            {
                self.requested = Some(request);
            }
            return;
        }
        if self.has_landing
            && self.house.is_none()
            // The game stores intType as an int. A missing type means zero.
            && int::<i32>(&body["intType"]).is_some_and(|kind| kind != 0)
            && !self.locked(&request.cell)
        {
            self.move_to_cell(&request.cell, &request.pad);
        }
    }

    pub fn locked(&self, cell: &str) -> bool {
        self.kill_locks
            .iter()
            .any(|(name, needed)| *needed > self.kills && name.eq_ignore_ascii_case(cell))
    }

    pub fn move_to_cell(&mut self, cell: &str, pad: &str) {
        if let Some(me) = &mut self.me {
            cell.clone_into(&mut me.cell);
            pad.clone_into(&mut me.pad);
            if !pad.eq_ignore_ascii_case("none") {
                me.position = None;
            }
            self.target = None;
        }
    }

    pub fn walk(&mut self, x: i32, y: i32) {
        if let Some(me) = &mut self.me {
            me.position = Some((x, y));
        }
    }

    pub fn apply(&mut self, cmd: &str, body: &Value, now: Instant) {
        if let Some(update) = handler(cmd) {
            update(self, cmd, body, now);
        }
    }

    fn init_player(&mut self, entry: &Value, now: Instant) -> Result<(), &'static str> {
        let id = int(&entry["uid"]).map(EntityId).ok_or("invalid uid")?;
        let data = &entry["data"];
        if !data.is_object() {
            return Err("expected data object");
        }
        if Some(id) == self.player_id() {
            self.character.load(data, now);
        }
        if let Some(player) = self.player_mut(id) {
            player.fetched = true;
            player.vitals.fill_missing(data);
            player.level = int(&data["intLevel"]).or(player.level);
            if let Some(name) = data["strUsername"].as_str() {
                name.clone_into(&mut player.username);
            }
            if let Some(class) = data["strClassName"].as_str() {
                class.clone_into(&mut player.class);
            }
        }
        Ok(())
    }

    fn update_player(&mut self, name: &str, patch: &Value) {
        if let Some(me) = &mut self.me
            && me.named(name)
        {
            me.update(patch);
            if me.vitals.dead() || self.target().is_none() {
                self.target = None;
            }
        } else if let Some(p) = self.others.iter_mut().find(|p| p.named(name)) {
            p.update(patch);
        } else if let Some(id) = int(&patch["entID"]).map(EntityId) {
            let mut player = Player::new(id, name);
            player.update(patch);
            self.others.push(player);
        }
    }

    fn update_monster(&mut self, id: MonMapId, patch: &Value) {
        if let Some(&at) = self.by_id.get(&id) {
            let monster = &mut self.monsters[at];
            // A respawn confirms a living state even when maximum HP is unknown.
            let alive = !monster.vitals.dead() && monster.vitals.may_revive();
            monster.update(patch);
            if alive && monster.vitals.dead() {
                self.monster_deaths.push(id);
                self.kills = self.kills.saturating_add(1);
                if self.target == Some(id) {
                    self.target = None;
                }
            }
        }
    }

    fn replace_monster(&mut self, id: MonMapId, kind: MonsterId) {
        let Some(&at) = self.by_id.get(&id) else {
            return;
        };
        let Some(definition) = self.definitions.get(&kind) else {
            return;
        };
        let monster = &mut self.monsters[at];
        monster.definition = definition.clone();
        monster.level = definition.level;
        monster.vitals = Vitals {
            hp: Some(0),
            mp: Some(0),
            state: Some(0),
            max_hp: definition.max_hp,
            max_mp: definition.max_mp,
        };
        monster.auras = Auras::default();
        if self.target == Some(id) {
            self.target = None;
        }
    }

    fn arrive(&mut self, body: &Value, now: Instant) {
        self.area = int(&body["areaId"]).filter(|&id| id >= 0).map(AreaId);
        if self.area.is_none() {
            self.has_landing = false;
            crate::diagnostic::body("moveToArea", "invalid areaId", body);
            return;
        }
        self.map_file = None;
        self.area_name = body["areaName"].as_str().unwrap_or_default().into();
        self.map = body["strMapName"]
            .as_str()
            .unwrap_or_else(|| map_name(&self.area_name))
            .into();
        self.house = body["houseData"]["unm"].as_str().map(str::to_owned);
        self.pvp = !body["pvpTeam"].is_null();
        self.kills = int(&body["intKillCount"]).unwrap_or(0);
        self.kill_locks.clear();
        if let Some(locks) = body["objLock"].as_object() {
            self.kill_locks.extend(
                locks
                    .iter()
                    .filter_map(|(cell, n)| Some((cell.clone(), int(n)?))),
            );
        }
        self.others.clear();
        // Game.moveToArea merges the new branch into the previous self leaf.
        // Never carry a synthetic Enter/Spawn forward as a server landing.
        if let Some(me) = &mut self.me {
            me.position = None;
            if !self.has_landing {
                me.cell.clear();
                me.pad.clear();
            }
        }
        for leaf in rows(&body["uoBranch"]) {
            let Some(id) = int(&leaf["entID"]).map(EntityId) else {
                continue;
            };
            let name = leaf["uoName"]
                .as_str()
                .or_else(|| leaf["strUsername"].as_str())
                .unwrap_or_default();
            let player = if let Some(me) = &mut self.me
                && me.id == id
            {
                // Only omitted fields inherit the prior value. A malformed field
                // must not turn the old landing into a new acknowledgement.
                if leaf.get("strFrame").is_some_and(|cell| !cell.is_string()) {
                    me.cell.clear();
                }
                if leaf.get("strPad").is_some_and(|pad| !pad.is_string()) {
                    me.pad.clear();
                }
                me
            } else {
                self.others.push(Player::new(id, name));
                self.others.last_mut().unwrap()
            };
            player.update(leaf);
            player.auras.seed(&leaf["au"], now, &mut self.aura_seq);
        }
        if let Some(me) = &mut self.me {
            self.has_landing = [&me.cell, &me.pad]
                .into_iter()
                .all(|part| !part.trim().is_empty() && !part.contains(['%', '\0']));
            if me.cell.is_empty() {
                me.cell = "Enter".into();
            }
            if me.pad.is_empty() {
                me.pad = "Spawn".into();
            }
        }
        self.land_transfer(body);

        self.target = None;
        self.monsters.clear();
        self.by_id.clear();
        self.definitions.clear();
        for row in rows(&body["mondef"]) {
            if let Some(kind) = int(&row["MonID"]).map(MonsterId) {
                self.definitions
                    .insert(kind, MonsterDefinition::new(kind, row));
            }
        }
        let spots: HashMap<MonMapId, &Value> = rows(&body["monmap"])
            .iter()
            .filter_map(|row| Some((MonMapId(int(&row["MonMapID"])?), row)))
            .collect();
        let mut errors = RowErrors::new("moveToArea");
        for (index, row) in rows(&body["monBranch"]).iter().enumerate() {
            let Some(id) = int(&row["MonMapID"]).map(MonMapId).filter(|id| id.0 > 0) else {
                errors.record(format_args!("invalid monBranch[{index}].MonMapID"), row);
                continue;
            };
            let spot = spots.get(&id).copied().unwrap_or(row);
            let Some(kind) = int(&row["MonID"])
                .or_else(|| int(&spot["MonID"]))
                .map(MonsterId)
            else {
                errors.record(
                    format_args!("missing monster definition ID at monBranch[{index}]"),
                    row,
                );
                continue;
            };
            let definition = self
                .definitions
                .entry(kind)
                .or_insert_with(|| MonsterDefinition::new(kind, row));
            let mut monster = MonsterSpawn {
                id,
                definition: definition.clone(),
                cell: spot["strFrame"]
                    .as_str()
                    .or_else(|| row["strFrame"].as_str())
                    .unwrap_or_default()
                    .into(),
                level: int(&row["iLvl"]).unwrap_or(definition.level),
                aggressive: flex::bool(&spot["bRed"]).unwrap_or(false),
                vitals: Vitals {
                    max_hp: definition.max_hp,
                    max_mp: definition.max_mp,
                    ..Vitals::default()
                },
                auras: Auras::default(),
            };
            monster.update(row);
            monster.auras.seed(&row["au"], now, &mut self.aura_seq);
            self.by_id.insert(id, self.monsters.len());
            self.monsters.push(monster);
        }
    }
}

pub fn respawn_ids(body: &Value) -> impl Iterator<Item = MonMapId> + '_ {
    body[2]
        .as_str()
        .unwrap_or_default()
        .split(',')
        .filter_map(|part| part.trim().parse().ok().map(MonMapId))
        .chain(
            body[2]
                .as_i64()
                .and_then(|id| i32::try_from(id).ok())
                .map(MonMapId),
        )
}
