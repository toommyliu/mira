use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::time::{Duration, Instant};

use mira_protocol::{AreaId, EntityId, MonId, MonMapId, flex};
use serde::de::{self, DeserializeOwned, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::aura::{AuraChange, AuraDelta, Auras};
use crate::combat::{ActionResult, SaraEntry};
use crate::event::Event;
use crate::map::{Cell, MapFile};

pub const SPAWN: (&str, &str) = ("Enter", "Spawn");
const COUNTER_WARNING: &str = "prepares a counter attack";
const COUNTER_GRACE: Duration = Duration::from_secs(7);
const COUNTER_AURA_DEFAULT: Duration = Duration::from_secs(12);
const MAX_COUNTER_HOLD: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Room {
    pub area: AreaId,
    pub name: String,
    pub map_name: String,
    pub house_owner: Option<String>,
    pub file: String,
    pub cells: Vec<String>,
    #[serde(skip)]
    pub cells_loaded: bool,
    pub cell: String,
    pub pad: String,
    pub x: i32,
    pub y: i32,
    pub players: Vec<Player>,
    pub monsters: Vec<Monster>,
    pub zone: Option<String>,
    #[serde(skip)]
    pub spawn_point: (String, String),
    #[serde(skip)]
    pub kill_locks: BTreeMap<String, i64>,
    #[serde(skip)]
    pub kills: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Player {
    pub eid: EntityId,
    pub name: String,
    pub cell: Option<String>,
    pub pad: Option<String>,
    pub x: i32,
    pub y: i32,
    pub level: u32,
    pub class_name: String,
    pub hp: u32,
    pub max_hp: u32,
    pub mp: u32,
    pub max_mp: u32,
    pub state: CombatState,
    pub away: bool,
    pub auras: Auras,
    #[serde(skip)]
    pub fetched: bool,
}

impl Player {
    pub fn new(eid: EntityId, name: String, cell: Option<String>, fetched: bool) -> Player {
        Player {
            eid,
            name,
            cell,
            pad: None,
            x: 0,
            y: 0,
            level: 0,
            class_name: String::new(),
            hp: 0,
            max_hp: 0,
            mp: 0,
            max_mp: 0,
            state: CombatState::Idle,
            away: false,
            auras: Auras::default(),
            fetched,
        }
    }

    pub fn apply(&mut self, patch: &Vitals) {
        self.hp = patch.hp.unwrap_or(self.hp);
        self.max_hp = patch.max_hp.unwrap_or(self.max_hp);
        self.mp = patch.mp.unwrap_or(self.mp);
        self.max_mp = patch.max_mp.unwrap_or(self.max_mp);
        self.state = patch.state.unwrap_or(self.state);
    }

    pub fn learn(&mut self, info: &PeerInfo) {
        if !info.name.is_empty() {
            self.name.clone_from(&info.name);
        }
        if info.level > 0 {
            self.level = info.level;
        }
        if !info.class_name.is_empty() {
            self.class_name.clone_from(&info.class_name);
        }
        self.fetched = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CounterWindow {
    started: Instant,
    until: Instant,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Monster {
    pub id: MonMapId,
    pub mon_id: MonId,
    pub name: String,
    pub race: String,
    pub level: u32,
    pub cell: String,
    pub hp: u32,
    pub max_hp: u32,
    pub state: CombatState,
    pub aggressive: bool,
    pub auras: Auras,
    #[serde(skip)]
    counter: Option<CounterWindow>,
}

impl Monster {
    pub fn alive(&self) -> bool {
        self.state != CombatState::Dead && self.hp > 0
    }

    pub fn countering(&self, now: Instant) -> bool {
        self.counter.is_some_and(|window| now < window.until)
    }

    pub fn warn_counter(&mut self, now: Instant) {
        self.bump_counter(COUNTER_GRACE, now, true);
    }

    pub fn warn_counter_with_cast(&mut self, cast_time: Duration, now: Instant) {
        self.bump_counter(cast_time.saturating_add(COUNTER_GRACE), now, true);
    }

    pub fn extend_counter(&mut self, cast_time: Duration, now: Instant) {
        if self.countering(now) {
            self.bump_counter(cast_time.saturating_add(COUNTER_GRACE), now, false);
        }
    }

    fn bump_counter(&mut self, hold: Duration, now: Instant, allow_restart: bool) {
        let active = match self.counter {
            Some(window) if now < window.until || !allow_restart => Some(window),
            _ => None,
        };
        let started = active.map_or(now, |window| window.started);
        let Some(ceiling) = started.checked_add(MAX_COUNTER_HOLD) else {
            return;
        };
        if now >= ceiling {
            return;
        }
        let target = now
            .checked_add(hold.min(MAX_COUNTER_HOLD))
            .map_or(ceiling, |at| at.min(ceiling));
        let until = active.map_or(target, |window| window.until.max(target));
        self.counter = Some(CounterWindow { started, until });
    }

    pub fn apply_aura(&mut self, change: &AuraChange, now: Instant) -> Vec<AuraDelta> {
        let deltas = self.auras.apply(change, now);
        for entry in change
            .entries()
            .filter(|entry| is_counter_aura(&entry.name))
        {
            if change.is_final_removal(&entry.name) {
                self.counter = None;
            } else if !change.removes() {
                let hold = entry
                    .duration
                    .filter(|&dur| dur > 0.0)
                    .and_then(|dur| Duration::try_from_secs_f64(dur).ok())
                    .map_or(COUNTER_AURA_DEFAULT, |dur| {
                        dur.saturating_add(COUNTER_GRACE)
                    });
                self.bump_counter(hold, now, entry.is_new);
            }
        }
        deltas
    }

    pub fn counter_deadline(&self) -> Option<Instant> {
        self.counter.map(|window| window.until)
    }
}

pub fn is_counter_aura(name: &str) -> bool {
    name.eq_ignore_ascii_case("Counter Attack")
        || name.eq_ignore_ascii_case("Empowered Counter Attack")
}

pub fn counter_warning(message: &str) -> bool {
    let mut normalized = String::with_capacity(message.len());
    let mut space = false;
    for ch in message.chars() {
        if ch.is_ascii_whitespace() {
            if !space && !normalized.is_empty() {
                normalized.push(' ');
                space = true;
            }
        } else {
            normalized.push(ch.to_ascii_lowercase());
            space = false;
        }
    }
    normalized.contains(COUNTER_WARNING)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CombatState {
    Dead,
    #[default]
    Idle,
    InCombat,
}

impl<'de> Deserialize<'de> for CombatState {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match flex::int::<_, i64>(d)? {
            0 => Ok(CombatState::Dead),
            1 => Ok(CombatState::Idle),
            2 => Ok(CombatState::InCombat),
            n => Err(de::Error::custom(format!("unknown combat state {n}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Spot {
    pub map: String,
    pub cell: String,
    pub pad: String,
}

pub fn names_room(name: &str) -> bool {
    name.rsplit_once('-')
        .is_some_and(|(_, room)| !room.is_empty() && room.bytes().all(|b| b.is_ascii_digit()))
}

pub fn names_house(name: &str) -> bool {
    without_room(name).eq_ignore_ascii_case("house")
}

fn without_room(name: &str) -> &str {
    name.rsplit_once('-').map_or(name, |(base, _)| base)
}

impl MoveToArea {
    pub fn is_for(&self, requested: &str) -> bool {
        if names_room(requested) {
            return self.name.eq_ignore_ascii_case(requested);
        }
        without_room(&self.name).eq_ignore_ascii_case(requested)
            || (!self.map_name.is_empty() && self.map_name.eq_ignore_ascii_case(requested))
    }
}

impl Room {
    pub fn arriving(
        area: MoveToArea,
        me: Option<EntityId>,
        requested: Option<Spot>,
    ) -> (Room, Option<Mine>) {
        let requested = requested.filter(|spot| area.is_for(&spot.map));
        let (mine, others): (Vec<AreaPlayer>, Vec<AreaPlayer>) =
            area.players.into_iter().partition(|p| Some(p.eid) == me);
        let placed = mine.first().filter(|p| !p.cell.is_empty()).map(|p| {
            let pad = if p.pad.is_empty() { SPAWN.1 } else { &p.pad };
            (p.cell.clone(), pad.to_owned())
        });
        let ((cell, pad), (x, y)) = match requested {
            Some(spot) => ((spot.cell, spot.pad), (0, 0)),
            None => (
                placed.unwrap_or_else(|| (SPAWN.0.to_owned(), SPAWN.1.to_owned())),
                mine.first().map_or((0, 0), |p| (p.tx, p.ty)),
            ),
        };
        let map_name = if area.map_name.is_empty() {
            without_room(&area.name).to_owned()
        } else {
            area.map_name
        };
        let house_owner = area
            .house_data
            .as_ref()
            .and_then(|data| data.get("unm").and_then(Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let room = Room {
            area: area.area,
            name: area.name,
            map_name,
            house_owner,
            file: area.file,
            cells: vec![],
            cells_loaded: false,
            cell,
            pad,
            x,
            y,
            players: others
                .into_iter()
                .map(|p| {
                    let cell = Some(p.cell).filter(|cell| !cell.is_empty());
                    let mut player = Player::new(p.eid, p.name, cell, false);
                    player.pad = Some(p.pad).filter(|pad| !pad.is_empty());
                    (player.x, player.y) = (p.tx, p.ty);
                    player.level = p.level;
                    player.away = p.afk;
                    player.apply(&p.vitals);
                    player
                })
                .collect(),
            monsters: monsters(area.monster_types, area.monster_spots, area.monsters),
            zone: None,
            spawn_point: (SPAWN.0.to_owned(), SPAWN.1.to_owned()),
            kill_locks: area.kill_locks,
            kills: area.kills,
        };
        let mine = mine.into_iter().next().map(|p| Mine {
            vitals: p.vitals,
            away: p.afk,
            name: p.name,
        });
        (room, mine)
    }

    pub fn load_map(&mut self, map: &MapFile) {
        self.cells = map.cells.iter().map(|cell| cell.name.clone()).collect();
        self.cells_loaded = true;
        if (self.x, self.y) == (0, 0) {
            (self.x, self.y) = map.arrival(&self.cell, &self.pad);
        }
    }

    pub fn locked(&self, cell: &str) -> bool {
        self.kill_locks
            .iter()
            .find(|(locked, _)| locked.eq_ignore_ascii_case(cell))
            .is_some_and(|(_, needed)| self.kills < *needed)
    }

    pub fn has_cell(&self, cell: &str) -> bool {
        !self.cells_loaded || self.cells.iter().any(|c| c.eq_ignore_ascii_case(cell))
    }

    pub fn monster(&self, id: MonMapId) -> Option<&Monster> {
        self.monsters.iter().find(|m| m.id == id)
    }

    pub fn monster_mut(&mut self, id: MonMapId) -> Option<&mut Monster> {
        self.monsters.iter_mut().find(|m| m.id == id)
    }

    pub fn is_in(&self, requested: &str) -> bool {
        if names_room(requested) {
            return self.name.eq_ignore_ascii_case(requested);
        }
        without_room(&self.name).eq_ignore_ascii_case(requested)
            || (!self.map_name.is_empty() && self.map_name.eq_ignore_ascii_case(requested))
    }

    pub fn add_player(&mut self, eid: EntityId, name: String) -> Option<Event> {
        if self.players.iter().any(|p| p.eid == eid) {
            return None;
        }
        let event = Event::PlayerEntered { name: name.clone() };
        self.players.push(Player::new(eid, name, None, false));
        Some(event)
    }

    pub fn player_by_id(&mut self, eid: EntityId) -> Option<&mut Player> {
        self.players.iter_mut().find(|p| p.eid == eid)
    }

    pub fn player_named(&mut self, name: &str) -> Option<&mut Player> {
        self.players
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn remove_player(&mut self, eid: EntityId) -> Option<String> {
        let at = self.players.iter().position(|p| p.eid == eid)?;
        Some(self.players.remove(at).name)
    }

    pub fn apply_player_patch(&mut self, name: &str, patch: PlayerPatch) -> Option<Event> {
        let player = self.player_named(name)?;
        player.apply(&patch.vitals);
        if let Some(away) = patch.afk {
            player.away = away;
        }
        if let Some(level) = patch.level {
            player.level = level;
        }
        let jumped = patch.cell.is_some() && patch.pad.is_some();
        if let Some(cell) = patch.cell {
            let changed = player.cell.as_deref() != Some(cell.as_str());
            player.cell = Some(cell);
            if changed {
                (player.x, player.y) = (0, 0);
            }
        }
        if let Some(pad) = patch.pad {
            player.pad = Some(pad);
            (player.x, player.y) = (0, 0);
        }
        if jumped {
            return Some(Event::PlayerJumped {
                name: player.name.clone(),
                cell: player.cell.clone().unwrap_or_default(),
                pad: player.pad.clone().unwrap_or_default(),
            });
        }
        let (Some(x), Some(y)) = (patch.tx, patch.ty) else {
            return None;
        };
        (player.x, player.y) = (x, y);
        Some(Event::PlayerWalked {
            name: player.name.clone(),
            cell: player.cell.clone().unwrap_or_default(),
            x,
            y,
        })
    }

    pub fn patch_monster(&mut self, id: MonMapId, patch: &Vitals) {
        let Some(monster) = self.monsters.iter_mut().find(|m| m.id == id) else {
            return;
        };
        let was_alive = monster.alive();
        if let Some(max_hp) = patch.max_hp
            && max_hp > 0
        {
            monster.max_hp = max_hp;
        }
        if let Some(hp) = patch.hp {
            monster.hp = hp;
            if monster.max_hp == 0 && hp > 0 {
                monster.max_hp = hp;
            }
        }
        if let Some(state) = patch.state {
            monster.state = state;
            if state == CombatState::Idle && patch.hp.is_none() && monster.hp == 0 {
                monster.hp = monster.max_hp.max(1);
            }
            if state != CombatState::InCombat {
                monster.auras.clear();
                monster.counter = None;
            }
        }
        if was_alive && !monster.alive() {
            self.kills = self.kills.saturating_add(1);
            if monster.cell.eq_ignore_ascii_case(&self.cell) {
                monster.auras.clear();
                monster.counter = None;
            }
        }
    }

    pub fn respawn_monster(&mut self, id: MonMapId) {
        if let Some(monster) = self.monsters.iter_mut().find(|m| m.id == id) {
            monster.hp = monster.max_hp.max(1);
            monster.state = CombatState::Idle;
            monster.auras.clear();
            monster.counter = None;
        }
    }

    pub fn aggro_candidates(&self) -> Vec<MonMapId> {
        self.monsters
            .iter()
            .filter(|m| m.cell.eq_ignore_ascii_case(&self.cell) && m.alive())
            .map(|m| m.id)
            .collect()
    }

    pub fn unfetched_cellmates(&self) -> Vec<EntityId> {
        self.players
            .iter()
            .filter(|p| {
                !p.fetched
                    && p.cell
                        .as_deref()
                        .is_some_and(|cell| cell.eq_ignore_ascii_case(&self.cell))
            })
            .map(|p| p.eid)
            .collect()
    }
}

pub fn cell_names(cells: &[Cell]) -> Vec<String> {
    cells.iter().map(|cell| cell.name.clone()).collect()
}

fn monsters(
    types: Vec<MonsterType>,
    spots: Vec<MonsterSpot>,
    branches: Vec<MonsterBranch>,
) -> Vec<Monster> {
    let by_id: HashMap<MonId, MonsterType> = types.into_iter().map(|t| (t.mon_id, t)).collect();
    let by_map: HashMap<MonMapId, MonsterSpot> = spots.into_iter().map(|s| (s.id, s)).collect();
    branches
        .into_iter()
        .map(|branch| {
            let kind = by_id.get(&branch.mon_id);
            let spot = by_map.get(&branch.id);
            let max_hp = if branch.max_hp > 0 {
                branch.max_hp
            } else {
                branch.hp
            };
            Monster {
                id: branch.id,
                mon_id: branch.mon_id,
                name: kind.map_or_else(String::new, |k| k.name.clone()),
                race: kind.map_or_else(String::new, |k| k.race.clone()),
                level: branch.level.or_else(|| kind.map(|k| k.level)).unwrap_or(0),
                cell: spot.map_or_else(String::new, |s| s.cell.clone()),
                hp: branch.hp,
                max_hp,
                state: branch.state,
                aggressive: spot.is_some_and(|s| s.aggressive)
                    || kind.is_some_and(|k| k.aggressive),
                auras: Auras::default(),
                counter: None,
            }
        })
        .collect()
}

pub struct Mine {
    pub vitals: Vitals,
    pub away: bool,
    pub name: String,
}

#[derive(Deserialize)]
pub struct MoveToArea {
    #[serde(rename = "areaId")]
    pub area: AreaId,
    #[serde(rename = "areaName")]
    pub name: String,
    #[serde(rename = "strMapName", default)]
    pub map_name: String,
    #[serde(rename = "strMapFileName", default)]
    pub file: String,
    #[serde(rename = "objHouseData", default)]
    house_data: Option<Value>,
    #[serde(rename = "uoBranch", default, deserialize_with = "tolerant_vec")]
    players: Vec<AreaPlayer>,
    #[serde(rename = "mondef", default, deserialize_with = "tolerant_vec")]
    monster_types: Vec<MonsterType>,
    #[serde(rename = "monmap", default, deserialize_with = "tolerant_vec")]
    monster_spots: Vec<MonsterSpot>,
    #[serde(rename = "monBranch", default, deserialize_with = "tolerant_vec")]
    monsters: Vec<MonsterBranch>,
    #[serde(rename = "objLock", default, deserialize_with = "kill_locks")]
    kill_locks: BTreeMap<String, i64>,
    #[serde(rename = "intKillCount", default, deserialize_with = "nullable_i64")]
    kills: i64,
}

fn kill_locks<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, i64>, D::Error> {
    let mut locks = BTreeMap::new();
    if let Value::Object(raw) = Value::deserialize(d)? {
        for (cell, value) in raw {
            if let Ok(needed) = flex::int::<_, i64>(value) {
                locks.insert(cell, needed);
            }
        }
    }
    Ok(locks)
}

fn nullable_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(flex::opt_int(d)?.unwrap_or(0))
}

#[derive(Deserialize)]
struct AreaPlayer {
    #[serde(rename = "entID")]
    eid: EntityId,
    #[serde(rename = "strUsername", default)]
    name: String,
    #[serde(rename = "strFrame", default)]
    cell: String,
    #[serde(rename = "strPad", default)]
    pad: String,
    #[serde(default, deserialize_with = "flex::int")]
    tx: i32,
    #[serde(default, deserialize_with = "flex::int")]
    ty: i32,
    #[serde(rename = "intLevel", default, deserialize_with = "flex::int")]
    level: u32,
    #[serde(default, deserialize_with = "flex::bool")]
    afk: bool,
    #[serde(flatten)]
    vitals: Vitals,
}

#[derive(Deserialize)]
struct MonsterType {
    #[serde(rename = "MonID")]
    mon_id: MonId,
    #[serde(rename = "strMonName", default)]
    name: String,
    #[serde(rename = "sRace", default)]
    race: String,
    #[serde(rename = "iLvl", default, deserialize_with = "flex::int")]
    level: u32,
    #[serde(rename = "bRed", default, deserialize_with = "flex::bool")]
    aggressive: bool,
}

#[derive(Deserialize)]
struct MonsterSpot {
    #[serde(rename = "MonMapID")]
    id: MonMapId,
    #[serde(rename = "strFrame", default)]
    cell: String,
    #[serde(rename = "bRed", default, deserialize_with = "flex::bool")]
    aggressive: bool,
}

#[derive(Deserialize)]
struct MonsterBranch {
    #[serde(rename = "MonMapID")]
    id: MonMapId,
    #[serde(rename = "MonID")]
    mon_id: MonId,
    #[serde(rename = "intHP", default, deserialize_with = "flex::int")]
    hp: u32,
    #[serde(rename = "intHPMax", default, deserialize_with = "flex::int")]
    max_hp: u32,
    #[serde(rename = "iLvl", default, deserialize_with = "flex::opt_int")]
    level: Option<u32>,
    #[serde(rename = "intState", default)]
    state: CombatState,
}

#[derive(Debug, Default, Deserialize)]
pub struct Vitals {
    #[serde(rename = "intHP", default, deserialize_with = "flex::opt_int")]
    pub hp: Option<u32>,
    #[serde(rename = "intHPMax", default, deserialize_with = "flex::opt_int")]
    pub max_hp: Option<u32>,
    #[serde(rename = "intMP", default, deserialize_with = "flex::opt_int")]
    pub mp: Option<u32>,
    #[serde(rename = "intMPMax", default, deserialize_with = "flex::opt_int")]
    pub max_mp: Option<u32>,
    #[serde(rename = "intState", default)]
    pub state: Option<CombatState>,
}

#[derive(Deserialize)]
pub struct PlayerUpdate {
    #[serde(rename = "unm")]
    pub name: String,
    pub o: PlayerPatch,
}

#[derive(Debug, Default, Deserialize)]
pub struct PlayerPatch {
    #[serde(flatten)]
    pub vitals: Vitals,
    #[serde(rename = "strFrame", default)]
    pub cell: Option<String>,
    #[serde(rename = "strPad", default)]
    pub pad: Option<String>,
    #[serde(default, deserialize_with = "flex::opt_int")]
    pub tx: Option<i32>,
    #[serde(default, deserialize_with = "flex::opt_int")]
    pub ty: Option<i32>,
    #[serde(default, deserialize_with = "flex::opt_bool")]
    pub afk: Option<bool>,
    #[serde(rename = "intLevel", default, deserialize_with = "flex::opt_int")]
    pub level: Option<u32>,
}

impl PlayerPatch {
    pub fn from_xt(fields: &str) -> PlayerPatch {
        let mut patch = PlayerPatch::default();
        for (key, value) in fields.split(',').filter_map(|pair| pair.split_once(':')) {
            match key {
                "intHP" => patch.vitals.hp = value.parse().ok(),
                "intHPMax" => patch.vitals.max_hp = value.parse().ok(),
                "intMP" => patch.vitals.mp = value.parse().ok(),
                "intMPMax" => patch.vitals.max_mp = value.parse().ok(),
                "intState" => {
                    patch.vitals.state = match value {
                        "0" => Some(CombatState::Dead),
                        "1" => Some(CombatState::Idle),
                        "2" => Some(CombatState::InCombat),
                        _ => None,
                    };
                }
                "strFrame" if !value.is_empty() => patch.cell = Some(value.to_owned()),
                "strPad" if !value.is_empty() => patch.pad = Some(value.to_owned()),
                "tx" => patch.tx = value.parse().ok(),
                "ty" => patch.ty = value.parse().ok(),
                "afk" => patch.afk = Some(value.eq_ignore_ascii_case("true") || value == "1"),
                "intLevel" => patch.level = value.parse().ok(),
                _ => {}
            }
        }
        patch
    }
}

#[derive(Deserialize)]
pub struct MonsterUpdate {
    pub id: MonMapId,
    pub o: Vitals,
}

#[derive(Deserialize)]
pub struct PeerData {
    #[serde(rename = "a", default)]
    pub data: Vec<PeerEntry>,
}

#[derive(Deserialize)]
pub struct PeerEntry {
    pub uid: EntityId,
    pub data: PeerInfo,
}

#[derive(Deserialize)]
pub struct PeerInfo {
    #[serde(rename = "intLevel", default, deserialize_with = "flex::int")]
    pub level: u32,
    #[serde(rename = "strClassName", default)]
    pub class_name: String,
    #[serde(rename = "strUsername", default)]
    pub name: String,
}

#[derive(Deserialize)]
pub struct Tick {
    #[serde(rename = "m", default, deserialize_with = "tolerant_map")]
    pub monsters: HashMap<String, Vitals>,
    #[serde(rename = "p", default, deserialize_with = "tolerant_map")]
    pub players: HashMap<String, Vitals>,
    #[serde(rename = "a", default, deserialize_with = "tolerant_vec")]
    pub auras: Vec<AuraChange>,
    #[serde(default, deserialize_with = "tolerant_vec")]
    pub sarsa: Vec<ActionResult>,
    #[serde(default, deserialize_with = "tolerant_vec")]
    pub sara: Vec<SaraEntry>,
    #[serde(default, deserialize_with = "tolerant_vec")]
    pub anims: Vec<Anim>,
}

pub struct DecodedTick {
    pub results: Vec<ActionResult>,
    pub cast_times: Vec<(MonMapId, Duration)>,
    pub auras: Vec<AuraChange>,
    pub anims: Vec<Anim>,
    pub monsters: HashMap<String, Vitals>,
    pub players: HashMap<String, Vitals>,
}

impl Tick {
    pub fn into_decoded(self) -> DecodedTick {
        let mut cast_times = Vec::new();
        let mut results = self.sarsa;
        for entry in self.sara {
            if let Some(ct) = entry.monster_cast_time() {
                cast_times.push(ct);
            }
            if let Some(result) = entry.into_result() {
                results.push(result);
            }
        }
        DecodedTick {
            results,
            cast_times,
            auras: self.auras,
            anims: self.anims,
            monsters: self.monsters,
            players: self.players,
        }
    }
}

fn tolerant_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let Value::Array(items) = Value::deserialize(d)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter(|raw| !raw.is_null())
        .filter_map(|raw| serde_json::from_value(raw).ok())
        .collect())
}

fn tolerant_map<'de, D, T>(d: D) -> Result<HashMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Value::deserialize(d)?;
    let Value::Object(map) = raw else {
        return Ok(HashMap::new());
    };
    let mut out = HashMap::with_capacity(map.len());
    for (key, value) in map {
        if !value.is_null()
            && let Ok(item) = serde_json::from_value(value)
        {
            out.insert(key, item);
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct Anim {
    #[serde(rename = "cInf", default)]
    pub caster: String,
    #[serde(default, deserialize_with = "anim_message")]
    pub msg: String,
}

fn anim_message<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    struct AnimMessage;

    impl<'de> Visitor<'de> for AnimMessage {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a string or null")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.to_owned())
        }

        fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(v)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(String::new())
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(String::new())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut lines = Vec::new();
            while let Some(line) = seq.next_element::<String>()? {
                lines.push(line);
            }
            Ok(lines.join(","))
        }
    }

    d.deserialize_any(AnimMessage)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn counter_holds_are_bounded_and_survive_partial_stack_removal() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let change = |json: Value| -> AuraChange { serde_json::from_value(json).unwrap() };
        let mut monster = Monster {
            id: MonMapId(1),
            mon_id: MonId(10),
            name: "Mosquito".into(),
            race: String::new(),
            level: 50,
            cell: "Enter".into(),
            hp: 10,
            max_hp: 10,
            state: CombatState::InCombat,
            aggressive: false,
            auras: Auras::default(),
            counter: None,
        };
        assert!(counter_warning("<mon> prepares   a Counter Attack!"));
        monster.warn_counter(now);
        assert!(monster.countering(at(6900)));
        monster.extend_counter(Duration::from_millis(4500), now);
        assert!(monster.countering(at(11_400)));
        assert!(!monster.countering(at(11_600)));

        monster.apply_aura(
            &change(json!({"cmd": "aura++", "tInf": "m:1",
                "auras": [{"nam": "Empowered Counter Attack", "dur": 6, "stk": 2}]})),
            at(1000),
        );
        assert!(monster.countering(at(13_900)));
        monster.apply_aura(
            &change(json!({"cmd": "aura++", "tInf": "m:1",
                "auras": [{"nam": "Empowered Counter Attack", "dur": 20}]})),
            at(10_000),
        );
        monster.apply_aura(
            &change(json!({"cmd": "aura++", "tInf": "m:1",
                "auras": [{"nam": "Empowered Counter Attack", "dur": 20}]})),
            at(25_000),
        );
        assert!(monster.countering(at(29_900)));
        assert!(!monster.countering(at(30_000)));
        // A non-new refresh arriving at or after the 30s ceiling does not reopen the same window.
        monster.apply_aura(
            &change(json!({"cmd": "aura++", "tInf": "m:1",
                "auras": [{"nam": "Empowered Counter Attack", "dur": 20}]})),
            at(30_000),
        );
        assert!(!monster.countering(at(30_500)));

        monster.apply_aura(
            &change(json!({"cmd": "aura--", "tInf": "m:1",
                "aura": {"nam": "Empowered Counter Attack", "stk": 1}})),
            at(2000),
        );
        assert!(monster.countering(at(13_900)));

        monster.apply_aura(
            &change(json!({"cmd": "aura--", "tInf": "m:1",
                "aura": {"nam": "Empowered Counter Attack"}})),
            at(3000),
        );
        assert!(!monster.countering(at(3000)));
    }

    #[test]
    fn tick_tolerates_null_or_unexpected_sections_and_array_anim_messages() {
        let tick: Tick = serde_json::from_value(json!({
            "m": {"1": {"intHP": 42}},
            "a": [null, {"cmd": "aura+", "tInf": "m:1", "auras": [{"nam": "Burn", "dur": 4}]}],
            "anims": [
                {"cInf": "m:2", "msg": ["Swordhaven falls", " and so do you."]}
            ],
            "sara": [
                null,
                {"actionResult": {"cInf": "m:3", "ct": 4500}},
                {"actionResult": {"actID": 9, "cInf": "p:7", "tInf": "m:1"}, "iRes": 1},
                {"actionResult": {"cInf": "p:7"}, "actID": 10, "iRes": 0}
            ],
            "sarsa": {"unexpected": true}
        }))
        .unwrap();
        let decoded = tick.into_decoded();
        assert_eq!(decoded.monsters["1"].hp, Some(42));
        assert_eq!(decoded.auras.len(), 1);
        assert_eq!(decoded.anims[0].msg, "Swordhaven falls, and so do you.");
        assert_eq!(
            decoded.cast_times,
            [(MonMapId(3), Duration::from_millis(4500))]
        );
        let acts: Vec<_> = decoded.results.iter().map(|r| (r.act, r.result)).collect();
        assert_eq!(acts, [(9, 1), (10, 0)]);

        let peers: PeerData = serde_json::from_value(json!({
            "a": [{"uid": 8, "data": {"intLevel": 90, "strClassName": "VHL", "strUsername": "ally"}}]
        }))
        .unwrap();
        assert_eq!(peers.data.len(), 1);
        assert_eq!(peers.data[0].data.class_name, "VHL");
    }

    #[test]
    fn arrival_matches_explicit_rooms_and_clears_coords_on_requested_jump() {
        let area = |name: &str| -> MoveToArea {
            serde_json::from_value(json!({
                "areaId": 1, "areaName": name, "strMapName": "xantown",
                "uoBranch": [{"entID": 7, "strUsername": "player1", "strFrame": "r3", "strPad": "Right", "tx": 222, "ty": 333}],
            }))
            .unwrap()
        };
        let spot = |map: &str| Spot {
            map: map.into(),
            cell: "r7".into(),
            pad: "Left".into(),
        };
        let me = Some(EntityId(7));
        let (room, _) = Room::arriving(area("xantown-1111"), me, Some(spot("xantown-2222")));
        assert_eq!(
            (room.cell.as_str(), room.pad.as_str(), room.x, room.y),
            ("r3", "Right", 222, 333)
        );

        let (room, _) = Room::arriving(area("xantown-2222"), me, Some(spot("xantown-2222")));
        assert_eq!(
            (room.cell.as_str(), room.pad.as_str(), room.x, room.y),
            ("r7", "Left", 0, 0)
        );

        let (room, _) = Room::arriving(area("xantown-2"), me, Some(spot("xantown")));
        assert_eq!(
            (room.cell.as_str(), room.pad.as_str(), room.x, room.y),
            ("r7", "Left", 0, 0)
        );
    }

    #[test]
    fn player_patch_unifies_xt_and_json_updates() {
        let area: MoveToArea = serde_json::from_value(json!({
            "areaId": 1, "areaName": "battleon-1",
            "uoBranch": [
                {"entID": 7, "strUsername": "player1", "strFrame": "Enter", "strPad": "Spawn"},
                {"entID": 8, "strUsername": "ally", "strFrame": "Enter", "strPad": "Spawn", "intHP": 100, "intState": 2}
            ],
        }))
        .unwrap();
        let (mut room, _) = Room::arriving(area, Some(EntityId(7)), None);

        let jumped = room.apply_player_patch(
            "ally",
            PlayerPatch::from_xt(
                "strFrame:r2,strPad:Right,px:500,py:375,mvts:-1,mvtd:0,tx:0,ty:0,bResting:false",
            ),
        );
        assert_eq!(
            jumped,
            Some(Event::PlayerJumped {
                name: "ally".into(),
                cell: "r2".into(),
                pad: "Right".into(),
            })
        );
        assert_eq!((room.players[0].x, room.players[0].y), (0, 0));

        let walked = room.apply_player_patch(
            "ally",
            PlayerPatch::from_xt("tx:793,ty:353,sp:8,strFrame:r2,intState:0,intHP:0,afk:true"),
        );
        assert_eq!(
            walked,
            Some(Event::PlayerWalked {
                name: "ally".into(),
                cell: "r2".into(),
                x: 793,
                y: 353,
            })
        );
        assert_eq!(room.players[0].hp, 0);
        assert_eq!(room.players[0].state, CombatState::Dead);
        assert!(room.players[0].away);
    }

    #[test]
    fn respawn_restores_monster_even_when_max_hp_was_omitted() {
        let area: MoveToArea = serde_json::from_value(json!({
            "areaId": 1, "areaName": "farm-1",
            "uoBranch": [{"entID": 7, "strUsername": "player1", "strFrame": "Enter", "strPad": "Spawn"}],
            "mondef": [{"MonID": 10, "strMonName": "Slime", "iLvl": 25}],
            "monmap": [{"MonMapID": 1, "strFrame": "Enter", "bRed": 1}],
            "monBranch": [{"MonMapID": 1, "MonID": 10, "intHP": 500, "intState": 1}],
            "objLock": {"r2": 1},
            "intKillCount": null
        }))
        .unwrap();
        let (mut room, _) = Room::arriving(area, Some(EntityId(7)), None);
        assert_eq!(room.monsters[0].max_hp, 500);
        assert_eq!(room.monsters[0].level, 25);
        assert!(room.monsters[0].aggressive);
        let vitals = |json| -> Vitals { serde_json::from_value(json).unwrap() };
        room.patch_monster(MonMapId(1), &vitals(json!({"intHP": 0})));
        room.patch_monster(MonMapId(1), &vitals(json!({"intHP": 0, "intState": 0})));
        assert!(!room.monsters[0].alive());
        assert!(!room.locked("r2"));
        assert_eq!(room.kills, 1);

        room.respawn_monster(MonMapId(1));
        assert!(room.monsters[0].alive());
        assert_eq!(room.monsters[0].hp, 500);
        assert_eq!(room.monsters[0].state, CombatState::Idle);
    }
}
