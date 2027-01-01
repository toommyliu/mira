use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::{Auras, Checked, Events, Fields, Target, Vitals, World, WorldEvent, rows};
use crate::swf_scan::MapFile;
use crate::wire::{XtMessage, xt_afk, xt_leaf};
use crate::{AreaId, EntityId, MonId, MonMapId, flex};

#[derive(Debug, Default)]
pub struct Player {
    pub uid: Option<EntityId>,
    pub name: String,
    pub display_name: String,
    pub level: u32,
    pub class: String,
    pub guild: Option<String>,
    pub gender: String,
    pub pvp_team: Option<i32>,
    pub class_points: u32,
    pub cell: String,
    pub pad: String,
    pub x: i32,
    pub y: i32,
    pub afk: bool,
    pub resting: bool,
    pub vitals: Vitals,
    pub auras: Auras,
}

impl Player {
    fn resolve_pad(&mut self, map: &MapFile) {
        if (self.x, self.y) == (0, 0)
            && let Some(pad) = map.pad(&self.cell, &self.pad)
        {
            (self.x, self.y) = (pad.x as i32, pad.y as i32);
        }
    }
}

#[derive(Debug)]
pub struct MonsterDef {
    pub name: String,
    pub race: String,
    pub file: String,
    pub level: u32,
    pub max_hp: Option<i64>,
    pub max_mp: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Monster {
    pub mon_id: Option<MonId>,
    pub cell: String,
    pub aggressive: bool,
    pub friendly: bool,
    pub level: Option<u32>,
    pub vitals: Vitals,
    pub auras: Auras,
}

impl Monster {
    pub(super) fn update_reaction(&mut self, team: i32, react: &Value) {
        let Ok(team) = usize::try_from(team) else {
            return;
        };
        self.friendly = match react {
            Value::String(teams) => teams.split(',').nth(team).is_some_and(|s| s.trim() == "1"),
            _ => flex::bool(&react[team]).unwrap_or(false),
        };
    }
}

#[derive(Debug, PartialEq)]
pub enum CellMove {
    Door,
    Dungeon,
    GoTo {
        room: AreaId,
        cell: String,
        pad: String,
    },
    Respawn(AreaId),
}

#[derive(Debug, Default)]
pub struct Room {
    pub id: Option<AreaId>,
    pub name: String,
    pub map_name: String,
    pub filename: String,
    pub house_owner: Option<String>,
    pub pvp_team: Option<i32>,
    pub map: Option<Arc<MapFile>>,
    map_failed: bool,
    pending_door: Option<i64>,
    pub players: BTreeMap<String, Player>,
    pub definitions: BTreeMap<MonId, MonsterDef>,
    pub monsters: BTreeMap<MonMapId, Monster>,
    pub kill_locks: BTreeMap<String, u32>,
    pub kills: u32,
}

impl Room {
    pub const DEFAULT_SPAWN: (&str, &str) = ("Enter", "Spawn");

    pub fn locked(&self, cell: &str) -> bool {
        self.kill_locks
            .get(cell)
            .is_some_and(|&need| need > self.kills)
    }

    pub(super) fn player_mut(&mut self, name: &str) -> &mut Player {
        if !self.players.contains_key(name) {
            return self
                .players
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| Player {
                    name: name.into(),
                    ..Player::default()
                });
        }
        self.players.get_mut(name).unwrap()
    }

    fn update_player(&mut self, key: &str, data: &Value) -> Checked {
        let name = data["strUsername"]
            .as_str()
            .or(data["uoName"].as_str())
            .unwrap_or(key);
        if name.is_empty() || !data.is_object() {
            return Err("username");
        }
        let uid = data.num("entID")?.map(EntityId);
        let vitals = Vitals::deserialize(data).map_err(|_| "vitals")?;
        let map = self.map.clone();
        let player = self.player_mut(name);
        if data["strUsername"].is_string() {
            *player = Player {
                name: name.into(),
                uid: player.uid,
                guild: player.guild.take(),
                gender: std::mem::take(&mut player.gender),
                ..Player::default()
            };
        }
        player.uid = uid.or(player.uid);
        player.vitals.merge(vitals);
        player.pvp_team = data.num("pvpTeam")?.or(player.pvp_team);
        player.level = data.num("intLevel")?.unwrap_or(player.level);
        if data["strFrame"].is_string() || data["strPad"].is_string() {
            (player.x, player.y) = (0, 0);
        }
        player.x = data.num("tx")?.or(data.num("px")?).unwrap_or(player.x);
        player.y = data.num("ty")?.or(data.num("py")?).unwrap_or(player.y);
        player.afk = data.flag("afk")?.unwrap_or(player.afk);
        player.resting = data.flag("bResting")?.unwrap_or(player.resting);
        for (key, dest) in [
            ("uoName", &mut player.display_name),
            ("strFrame", &mut player.cell),
            ("strPad", &mut player.pad),
            ("strClassName", &mut player.class),
        ] {
            if let Some(value) = data[key].as_str() {
                value.clone_into(dest);
            }
        }
        if let Some(map) = map {
            player.resolve_pad(&map);
        }
        Ok(())
    }

    fn load(data: &Value, out: &mut Events) -> Checked<Self> {
        let mut room = Self {
            id: Some(AreaId(data.required("areaId")?)),
            name: data.text("areaName").into(),
            map_name: data.text("strMapName").into(),
            filename: data.text("strMapFileName").into(),
            house_owner: data["houseData"]["unm"].as_str().map(str::to_owned),
            pvp_team: data.num("pvpTeam")?,
            kills: data.num("intKillCount")?.unwrap_or(0),
            ..Self::default()
        };
        if let Some(locks) = data["objLock"].as_object() {
            for (cell, count) in locks {
                if let Ok(kills) = flex::int(count) {
                    room.kill_locks.insert(cell.clone(), kills);
                } else {
                    out.push(WorldEvent::Malformed("objLock"));
                }
            }
        }
        rows(data, "uoBranch", out, |_, row, _| {
            room.update_player("", row)
        });
        rows(data, "mondef", out, |_, row, _| {
            room.definitions.insert(
                MonId(row.required("MonID")?),
                MonsterDef {
                    name: row.text("strMonName").into(),
                    race: row.text("sRace").into(),
                    file: row.text("strMonFileName").into(),
                    level: row.num("intLevel")?.or(row.num("iLvl")?).unwrap_or(0),
                    max_hp: row.num("intHPMax")?,
                    max_mp: row.num("intMPMax")?,
                },
            );
            Ok(())
        });
        for section in ["monmap", "monBranch"] {
            rows(data, section, out, |_, row, _| {
                let id = MonMapId(row.required("MonMapID")?);
                let patch = Vitals::deserialize(row).map_err(|_| section)?;
                let mon = room.monsters.entry(id).or_default();
                mon.mon_id = row.num("MonID")?.map(MonId).or(mon.mon_id);
                if let Some(cell) = row["strFrame"].as_str() {
                    cell.clone_into(&mut mon.cell);
                }
                mon.aggressive = row.flag("bRed")?.unwrap_or(mon.aggressive);
                mon.level = row.num("iLvl")?.or(mon.level);
                if let (Some(team), Some(react)) = (room.pvp_team, row.get("react")) {
                    mon.update_reaction(team, react);
                }
                mon.vitals.merge(patch);
                if let Some(def) = mon.mon_id.and_then(|id| room.definitions.get(&id)) {
                    mon.vitals.max_hp = mon.vitals.max_hp.or(def.max_hp);
                    mon.vitals.max_mp = mon.vitals.max_mp.or(def.max_mp);
                }
                Ok(())
            });
        }
        Ok(room)
    }
}

fn player_leaf(text: &str) -> serde_json::Map<String, Value> {
    xt_leaf(text)
        .filter_map(|(key, value)| {
            let value = match key {
                "afk" => Value::Bool(xt_afk(value)?),
                _ => Value::from(value),
            };
            Some((key.into(), value))
        })
        .collect()
}

impl World {
    pub fn me(&self) -> Option<&Player> {
        self.room.players.get(&self.username)
    }

    pub(super) fn me_mut(&mut self) -> Option<&mut Player> {
        self.room.players.get_mut(&self.username)
    }

    pub fn set_map_file(&mut self, map: Arc<MapFile>) -> Vec<WorldEvent> {
        for player in self.room.players.values_mut() {
            player.resolve_pad(&map);
        }
        self.room.map = Some(map);
        self.room.map_failed = false;
        let mut events = Vec::new();
        if let Some(id) = self.room.pending_door.take() {
            self.move_through_door(id, &mut events);
        }
        events
    }

    pub fn fail_map_file(&mut self) -> Vec<WorldEvent> {
        self.room.map = None;
        self.room.map_failed = true;
        match self.room.pending_door.take() {
            Some(id) => vec![WorldEvent::UnresolvedDoor(id)],
            None => Vec::new(),
        }
    }

    fn move_through_door(&mut self, id: i64, out: &mut Events) {
        if let Some(map) = self.room.map.clone()
            && let Some(door) = self.me().and_then(|me| map.door(&me.cell, id))
        {
            if self.jump_local(&door.cell, &door.pad) {
                out.push(WorldEvent::Moved(CellMove::Door));
            }
        } else if self.room.map.is_none() && !self.room.map_failed {
            self.room.pending_door = Some(id);
        } else {
            out.push(WorldEvent::UnresolvedDoor(id));
        }
    }

    pub fn jump_local(&mut self, cell: &str, pad: &str) -> bool {
        self.room.pending_door = None;
        if self.room.locked(cell) || cell.is_empty() {
            return false;
        }
        if let Some(me) = self.room.players.get_mut(&self.username) {
            let moved = !me.cell.eq_ignore_ascii_case(cell);
            cell.clone_into(&mut me.cell);
            pad.clone_into(&mut me.pad);
            (me.x, me.y) = (0, 0);
            if let Some(map) = &self.room.map {
                me.resolve_pad(map);
            }
            if moved {
                self.target = None;
            }
            true
        } else {
            false
        }
    }

    pub(super) fn room_xt(&mut self, xt: &XtMessage<'_>, out: &mut Events) -> Checked {
        let arg = |i| xt.arg(i).ok_or("argument");
        let id = |idx| arg(idx)?.parse().map_err(|_| "id");
        match xt.cmd {
            "uotls" => {
                let name = arg(0)?;
                let changes = player_leaf(arg(1)?);
                if !changes.is_empty() {
                    self.room.update_player(name, &Value::Object(changes))?;
                }
            }
            "exitArea" => {
                let uid = EntityId(id(0)?);
                let key = arg(1)?.to_ascii_lowercase();
                self.room
                    .players
                    .retain(|name, p| *name != key && p.uid != Some(uid));
                if self.target == Some(Target::Player(uid)) {
                    self.target = None;
                }
                out.push(WorldEvent::PlayerLeft(uid));
            }
            "gtc" | "resTimed" => {
                let dest = xt.cell_and_pad();
                let (cell, pad) = match dest {
                    Some(dest) => dest,
                    None if xt.cmd == "resTimed" => Room::DEFAULT_SPAWN,
                    None => return Err("argument"),
                };
                if self.jump_local(cell, pad)
                    && let Some(room) = self.room.id
                {
                    out.push(WorldEvent::Moved(match dest {
                        Some(_) => CellMove::GoTo {
                            room,
                            cell: cell.into(),
                            pad: pad.into(),
                        },
                        None => CellMove::Respawn(room),
                    }));
                }
            }
            "dungeonMTC" if arg(0)? == "true" => {
                let (cell, pad) = arg(1)?.split_once(',').ok_or("dungeonMTC")?;
                if self.jump_local(cell, pad) {
                    out.push(WorldEvent::Moved(CellMove::Dungeon));
                }
            }
            "mtcid" => self.move_through_door(id(0)?, out),
            "mtls" => {
                self.monster_update(MonMapId(id(0)?), &xt_leaf(arg(1)?).collect(), out)?;
            }
            "respawnMon" => {
                for key in arg(0)?.split(',') {
                    let Ok(n) = key.trim().parse() else {
                        out.push(WorldEvent::Malformed("MonMapID"));
                        continue;
                    };
                    let id = MonMapId(n);
                    if let Some(mon) = self.room.monsters.get_mut(&id) {
                        if mon.vitals.dead() {
                            mon.vitals.state = Some(1);
                            mon.vitals.hp = mon.vitals.max_hp;
                        }
                        out.push(WorldEvent::MonsterRespawned(id));
                    }
                }
            }
            "spcs" => {
                let key = MonMapId(id(0)?);
                let mon_id = MonId(id(1)?);
                let def = self.room.definitions.get(&mon_id).ok_or("MonID")?;
                let mon = self.room.monsters.entry(key).or_default();
                mon.mon_id = Some(mon_id);
                mon.vitals = Vitals {
                    hp: Some(0),
                    state: Some(0),
                    mp: Some(0),
                    max_hp: def.max_hp,
                    max_mp: def.max_mp,
                };
                mon.auras = Auras::default();
                if self.target == Some(Target::Monster(key)) {
                    self.target = None;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn monster_update(&mut self, id: MonMapId, data: &Value, out: &mut Events) -> Checked {
        let patch = Vitals::deserialize(data).map_err(|_| "mtls")?;
        let team = self.room.pvp_team;
        let mon = self.monster_patch(id, patch, out);
        if let (Some(team), Some(react)) = (team, data.get("react")) {
            mon.update_reaction(team, react);
        }
        Ok(())
    }

    fn init_user(&mut self, row: &Value, now_ms: i64, out: &mut Events) -> Checked {
        let uid = EntityId(row.required("uid")?);
        let data = &row["data"];
        let name = data.text("strUsername");
        if name.is_empty() {
            return Err("strUsername");
        }
        let player = self.room.player_mut(name);
        name.clone_into(&mut player.name);
        player.uid = Some(uid);
        let mut initial = Vitals::deserialize(data).map_err(|_| "vitals")?;
        initial.merge(player.vitals);
        player.vitals = initial;
        player.level = data.num("intLevel")?.unwrap_or(player.level);
        if let Some(class) = data["strClassName"].as_str() {
            class.clone_into(&mut player.class);
        }
        player.class_points = data.num("iCP")?.unwrap_or(player.class_points);
        if data.get("guild").is_some() {
            player.guild = data["guild"]["Name"].as_str().map(str::to_owned);
        }
        if let Some(gender) = data["strGender"].as_str() {
            gender.clone_into(&mut player.gender);
        }
        if let Some(cell) = row["strFrame"].as_str() {
            cell.clone_into(&mut player.cell);
        }
        if let Some(pad) = row["strPad"].as_str() {
            pad.clone_into(&mut player.pad);
        }
        if Some(uid) == self.uid {
            self.char_id = data.num("CharID")?.or(self.char_id);
            self.access_level = data.num("intAccessLevel")?.unwrap_or(self.access_level);
            self.activation = data.num("intActivationFlag")?.unwrap_or(self.activation);
            self.balance(data)?;
            self.exp_to_level = data.num("intExpToLevel")?.unwrap_or(self.exp_to_level);
            self.inventory.bag_slots = data.num("iBagSlots")?.unwrap_or(self.inventory.bag_slots);
            self.inventory.bank_slots =
                data.num("iBankSlots")?.unwrap_or(self.inventory.bank_slots);
            self.inventory.house_slots = data
                .num("iHouseSlots")?
                .unwrap_or(self.inventory.house_slots);
            self.progress.load(data);
            self.boosts.load(data, now_ms, out)?;
        }
        Ok(())
    }

    pub(super) fn room_update(
        &mut self,
        cmd: &str,
        data: &Value,
        now_ms: i64,
        out: &mut Events,
    ) -> Checked {
        match cmd {
            "moveToArea" => {
                let mut room = Room::load(data, out)?;
                if let Some(uid) = self.uid {
                    let team = room.pvp_team;
                    let me = room.player_mut(&self.username);
                    me.pvp_team = team.or(me.pvp_team);
                    me.uid = Some(uid);
                    if let Some(old) = self.me_mut() {
                        if me.display_name.is_empty() {
                            me.display_name = std::mem::take(&mut old.display_name);
                            me.name = std::mem::take(&mut old.name);
                        }
                        me.auras = std::mem::take(&mut old.auras);
                        me.class = std::mem::take(&mut old.class);
                        me.class_points = old.class_points;
                        me.guild = old.guild.take();
                        me.gender = std::mem::take(&mut old.gender);
                    }
                    if me.cell.is_empty() {
                        me.cell = Room::DEFAULT_SPAWN.0.into();
                    }
                    if me.pad.is_empty() {
                        me.pad = Room::DEFAULT_SPAWN.1.into();
                    }
                }
                self.room = room;
                self.target = None;
                self.pending_purchases.clear();
                out.push(WorldEvent::AreaChanged);
            }
            "ga" | "gr" => {
                if let Some(player) = self
                    .room
                    .players
                    .get_mut(&data.text("unm").to_ascii_lowercase())
                {
                    player.guild = data["guild"]["Name"]
                        .as_str()
                        .map(str::to_owned)
                        .filter(|_| cmd == "ga");
                }
            }
            "uotls" => self.room.update_player(data.text("unm"), &data["o"])?,
            "mtls" => {
                let id = MonMapId(data.required("id")?);
                self.monster_update(id, &data["o"], out)?;
            }
            "initUserData" => self.init_user(data, now_ms, out)?,
            "initUserDatas" => rows(data, "a", out, |_, row, out| {
                self.init_user(row, now_ms, out)
            }),
            "updateClass" => {
                let uid = EntityId(data.required("uid")?);
                if let Some(player) = self.room.players.values_mut().find(|p| p.uid == Some(uid)) {
                    player.class = data.text("sClassName").into();
                    player.class_points = data.num("iCP")?.unwrap_or(0);
                    player.auras.passives.clear();
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
