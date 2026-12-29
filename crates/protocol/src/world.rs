use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::{
    Applied, Aura, AuraChange, Boost, CbPacket, CtPacket, Faction, Inventory, ItemPool, MapFile,
    MonMapId, Monster, MonsterId, Progress, Quest, RoomPlayer, Shop, State, TargetType, Vitals,
    flex, same_name, targets,
    wire::{Error, Packet, Xt},
};

// Only cold, irregular payloads (shop listings, inventory rows, etc.) need
// dynamic keys. Combat updates go straight into the shared typed packets.
pub(crate) trait Field {
    fn number(&self) -> Option<f64>;
    fn int(&self) -> Option<i32> {
        self.number().and_then(flex::whole)
    }
    fn n(&self) -> i32 {
        self.int().unwrap_or(0)
    }
    fn text(&self) -> &str;
    fn flag(&self) -> bool;
    fn success(&self) -> bool;
}

impl Field for Value {
    fn number(&self) -> Option<f64> {
        self.as_f64()
            .or_else(|| self.as_str()?.trim().parse().ok())
            .filter(|n| n.is_finite())
    }
    fn text(&self) -> &str {
        self.as_str().unwrap_or_default()
    }
    fn flag(&self) -> bool {
        self.as_bool() == Some(true) || self.n() != 0 || self.text() == "true"
    }
    fn success(&self) -> bool {
        ["bSuccess", "bitSuccess", "iRes"]
            .iter()
            .all(|key| self.get(*key).is_none_or(Field::flag))
    }
}

pub(crate) fn rows(data: &Value) -> impl Iterator<Item = (Option<i32>, &Value)> {
    data.as_array()
        .into_iter()
        .flatten()
        .map(|v| (None, v))
        .chain(
            data.as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.parse().ok(), v)),
        )
        .filter(|(_, v)| v.is_object())
}

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.
}

#[derive(Debug, Default)]
pub struct Room {
    pub id: i32,
    pub name: String,
    pub file: String,
    pub map: Option<Arc<MapFile>>,
    pub zone: String,
    pub players: Vec<RoomPlayer>,
    pub monsters: Vec<Monster>,
    pub target: Option<MonMapId>,
    pub kills: i32,
    pub(crate) custom_entry: bool,
    locks: HashMap<String, i32>,
}

impl Room {
    pub fn map_name(&self) -> &str {
        self.name
            .rsplit_once('-')
            .filter(|(_, room)| room.parse::<u32>().is_ok())
            .map_or(&self.name, |(map, _)| map)
    }
    pub fn locked(&self, cell: &str) -> bool {
        self.locks.get(cell).is_some_and(|n| *n > self.kills)
    }
    pub fn monster(&self, id: MonMapId) -> Option<&Monster> {
        self.monsters.iter().find(|m| m.mon_map_id == id)
    }
}

#[derive(Debug, Default, Clone)]
pub struct Action {
    pub reference: String,
    pub name: String,
    pub id: i32,
    pub cooldown: u32,
    pub mana: i32,
    pub target: String,
    pub max_targets: usize,
    pub unlocked: bool,
    pub range: i32,
}

impl Action {
    fn read(row: &Value) -> Self {
        Self {
            reference: row["ref"].text().into(),
            name: row["nam"].text().into(),
            id: row["id"].n(),
            cooldown: row["cd"].n().max(0) as u32,
            mana: row["mp"].n(),
            target: row["tgt"].text().into(),
            max_targets: row["tgtMax"].n().max(1) as usize,
            range: row["range"].n(),
            unlocked: row.get("isOK").is_none_or(Field::flag) && !row["lock"].flag(),
        }
    }
}

#[derive(Debug, Default)]
pub struct World {
    pub me: RoomPlayer,
    pub ready: bool,
    pub room: Room,
    pub aq: i32,
    pub char_id: i32,
    pub class_name: String,
    pub class_points: i32,
    pub gold: i32,
    pub coins: i32,
    pub xp: i32,
    pub xp_to_level: i32,
    pub member: bool,
    pub gender: String,
    pub inventory: Inventory,
    pub factions: Vec<Faction>,
    pub shop: Option<Shop>,
    pub hair_shop: Option<i32>,
    pub quests: Vec<Quest>,
    pub accepted: HashSet<i32>,
    pub progress: Progress,
    pub skills: Vec<Action>,
    pub consumable: Option<i32>,
    pub(crate) slotting: Option<(i32, i32, Instant)>,
    pub haste: f64,
    pub mana_rate: f64,
    pub boosts: [Option<Instant>; 4],
    // One monotonic wake-up for the earliest script-visible expiry (Unix ms).
    aura_expiry: Option<(Instant, f64)>,
}

#[derive(Debug, Default)]
pub enum Update {
    #[default]
    None,
    Area,
    Character,
    Class,
    Ready,
    Door(i32),
    Respawn(Option<(String, String)>),
    Combat(CtPacket),
    Battle(CbPacket),
    Result(Applied),
}

impl World {
    pub fn new(user_id: i32, name: &str) -> Self {
        Self {
            me: RoomPlayer::new(user_id, name),
            mana_rate: 1.,
            ..Self::default()
        }
    }

    pub fn allies(&self) -> impl Iterator<Item = &RoomPlayer> {
        self.room
            .players
            .iter()
            .filter(|p| p.cell == self.me.cell && p.hp > 0. && p.state != Some(State::Dead))
    }

    pub fn player(&self, name: &str) -> Option<&RoomPlayer> {
        std::iter::once(&self.me)
            .chain(&self.room.players)
            .find(|p| same_name(&p.username, name))
    }

    fn player_mut(&mut self, name: &str) -> Option<&mut RoomPlayer> {
        std::iter::once(&mut self.me)
            .chain(&mut self.room.players)
            .find(|p| same_name(&p.username, name))
    }

    pub fn place(&mut self, cell: &str, pad: &str) {
        self.me.cell = cell.into();
        self.me.pad = pad.into();
        self.me.position = self
            .room
            .map
            .as_ref()
            .and_then(|map| map.cell(cell))
            .and_then(|c| c.pads.iter().find(|p| p.name == pad))
            .map(|p| p.position);
        self.room.target = None;
    }

    pub fn apply(&mut self, packet: &Packet<'_>, now: Instant) -> Result<Update, Error> {
        self.expire_auras(now);
        match packet {
            Packet::System(msg) => {
                if let Some(id) = msg.user {
                    match msg.action.as_str() {
                        "uER"
                            if id != self.me.user_id
                                && !msg.name.is_empty()
                                && !self.room.players.iter().any(|p| p.user_id == id) =>
                        {
                            self.room.players.push(RoomPlayer::new(id, &msg.name))
                        }
                        "userGone" => self.room.players.retain(|p| p.user_id != id),
                        _ => {}
                    }
                }
            }
            Packet::Xt(fields) => return Ok(self.xt(*fields)),
            Packet::Json { cmd, data } => return self.json(cmd, data, now),
        }
        Ok(Update::None)
    }

    fn xt(&mut self, fields: Xt<'_>) -> Update {
        let first = fields.arg(0).unwrap_or_default();
        match fields.cmd {
            "warning" if first == "You cannot do that too soon after combat." => {
                self.slotting = None
            }
            "exitArea" => self
                .room
                .players
                .retain(|p| Some(p.user_id) != first.parse().ok()),
            "mtcid" => {
                if let Ok(id) = first.parse() {
                    return Update::Door(id);
                }
            }
            "resTimed" => {
                return Update::Respawn(
                    fields
                        .arg(0)
                        .zip(fields.arg(1))
                        .filter(|(c, p)| !c.is_empty() && !p.is_empty())
                        .map(|(c, p)| (c.into(), p.into())),
                );
            }
            "respawnMon" => {
                for id in first.split(',').filter_map(|s| s.parse().ok()) {
                    self.update_monster(
                        MonMapId(id),
                        Vitals {
                            state: Some(1),
                            ..Default::default()
                        },
                    );
                }
            }
            "mtls" => {
                if let Ok(id) = first.parse() {
                    let mut v = Vitals::default();
                    for (key, value) in fields
                        .arg(1)
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|s| s.split_once(':'))
                    {
                        let value = value.trim().parse().ok();
                        match key {
                            "intState" => v.state = value,
                            "intHP" => v.hp = value,
                            "intHPMax" => v.max_hp = value,
                            _ => {}
                        }
                    }
                    self.update_monster(MonMapId(id), v);
                }
            }
            "uotls" => {
                if let Some(p) = self.player_mut(first) {
                    for (k, v) in fields
                        .arg(1)
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|s| s.split_once(':'))
                    {
                        p.field(k, &Value::String(v.trim().into()));
                    }
                }
            }
            _ => {}
        }
        Update::None
    }

    pub fn json(&mut self, cmd: &str, data: &RawValue, now: Instant) -> Result<Update, Error> {
        match cmd {
            "ct" => {
                let tick: CtPacket = decode(data)?;
                self.tick(&tick.monsters, &tick.players, &tick.changes, now);
                return Ok(Update::Combat(tick));
            }
            "cb" => {
                let tick: CbPacket = decode(data)?;
                self.tick(&tick.monsters, &tick.players, &tick.changes, now);
                return Ok(Update::Battle(tick));
            }
            "sars" => return Ok(Update::Result(decode(data)?)),
            "aura+" | "aura++" | "aura+p" | "aura=" | "aura-" | "aura--" => {
                self.aura(&decode(data)?, now);
                return Ok(Update::None);
            }
            _ => {}
        }
        let read = || decode::<Value>(data);
        match cmd {
            "moveToArea" => {
                self.enter(&read()?)?;
                return Ok(Update::Area);
            }
            "initUserData" => {
                let row = read()?;
                if row["uid"].int() == Some(self.me.user_id) {
                    self.load(&row["data"], now);
                    return Ok(Update::Character);
                }
                self.learn_player(&row)
            }
            "initUserDatas" => {
                for (_, entry) in rows(&read()?["a"]) {
                    self.learn_player(entry);
                }
            }
            "loadInventoryBig" => {
                let row = read()?;
                self.inventory.load(&row);
                self.factions = rows(&row["factions"])
                    .filter_map(|(_, v)| Faction::read(v))
                    .collect();
                if !self.ready {
                    self.ready = true;
                    return Ok(Update::Ready);
                }
            }
            "mtls" => {
                let row = read()?;
                if let Some(id) = row["id"].int() {
                    self.update_monster(
                        MonMapId(id),
                        Vitals::deserialize(&row["o"]).map_err(|_| Error::Json)?,
                    );
                }
            }
            "uotls" => {
                let row = read()?;
                if let Some(p) = self.player_mut(row["unm"].text()) {
                    p.patch(&row["o"])
                }
            }
            "clearAuras" => self.me.auras.retain(|a| a.persistent),
            "event" => {
                if let Some(zone) = read()?["args"]["zoneSet"].as_str() {
                    self.room.zone = zone.into()
                }
            }
            "stu" => {
                let stats = &read()?["sta"];
                self.haste = stats["$tha"].number().unwrap_or(self.haste).clamp(-1., 0.5);
                self.mana_rate = stats["$cmc"].number().unwrap_or(self.mana_rate);
            }
            "sAct" => {
                let mut active: Vec<_> = rows(&read()?["actions"]["active"])
                    .map(|(_, v)| Action::read(v))
                    .collect();
                if let Some(prev) = self.skills.iter_mut().find(|s| s.reference == "i1")
                    && let Some(slot) = active.iter_mut().find(|s| s.reference == "i1")
                {
                    std::mem::swap(slot, prev);
                }
                self.skills = active;
            }
            "seia" => {
                let row = read()?;
                let slot = &row["o"];
                // Some servers omit the action ID. Only one geia can be outstanding.
                if let Some((_, expected, _)) = self.slotting
                    && slot["id"].int().is_some_and(|id| id != expected)
                {
                    return Ok(Update::None);
                }
                let pending = self.slotting.take();
                if !row.success() || !slot.is_object() {
                    return Ok(Update::None);
                }
                if let Some((id, _, _)) = pending {
                    self.consumable = Some(id);
                }
                if let Some(action) = self.skills.iter_mut().find(|s| s.reference == "i1") {
                    action.id = slot["id"].int().unwrap_or(action.id);
                    action.range = slot["range"].int().unwrap_or(action.range);
                    action.mana = slot["mp"].int().unwrap_or(action.mana);
                    if let Some(cd) = slot["cd"].int() {
                        action.cooldown = cd.max(0) as u32;
                    }
                    if let Some(tgt) = slot["tgt"].as_str() {
                        action.target = tgt.into();
                    }
                    if let Some(max) = slot["tgtMax"].int() {
                        action.max_targets = max.max(1) as usize;
                    }
                }
            }
            "balance" => self.balance(&read()?),
            "levelUp" => {
                let row = read()?;
                self.me.level = row["intLevel"].number().unwrap_or(self.me.level);
                self.xp = row["xp"].n();
                self.xp_to_level = row["intExpToLevel"].n();
            }
            "updateClass" => {
                let row = read()?;
                if row["uid"].n() != self.me.user_id {
                    return Ok(Update::None);
                }
                self.class_name = row["sClassName"].text().into();
                self.class_points = row["iCP"].n();
                self.sync_class();
                self.skills.retain(|skill| skill.reference == "i1");
                return Ok(Update::Class);
            }
            "addGoldExp" => {
                let row = read()?;
                self.gold = self.gold.saturating_add(row["intGold"].n());
                self.xp = self.xp.saturating_add(row["intExp"].n());
                if let Some(cp) = row["iCP"].int().filter(|cp| *cp != 0) {
                    self.class_points = self.class_points.saturating_add(cp);
                    self.sync_class();
                }
                if let Some(f) = self
                    .factions
                    .iter_mut()
                    .find(|f| f.faction_id == row["FactionID"].n())
                {
                    f.rep = f.rep.saturating_add(row["iRep"].n());
                    f.rank = rank(f.rep);
                }
            }
            "addFaction" => {
                if let Some(f) = Faction::read(&read()?["faction"]) {
                    self.factions.retain(|old| old.faction_id != f.faction_id);
                    self.factions.push(f);
                }
            }
            "xpboost" | "gboost" | "repboost" | "cpboost" => {
                let row = read()?;
                if let Some(kind) = crate::boost_kind("ServerUse", cmd) {
                    let secs = if row["op"] == "-" {
                        0
                    } else {
                        row["iSecsLeft"].n()
                    };
                    self.set_boost(kind, secs, now);
                }
            }
            "getQuests" | "acceptQuest" | "ccqr" | "updateQuest" | "setAchievement" => {
                self.quest_packet(cmd, &read()?)
            }
            "loadShop" | "loadHairShop" | "buyItem" | "sellItem" | "enhanceItemShop" => {
                self.shop_packet(cmd, &read()?)
            }
            "addItems" | "dropItem" | "getDrop" | "turnIn" | "removeItem" | "loadBank"
            | "bankFromInv" | "bankToInv" | "bankSwapInv" | "equipItem" | "unequipItem"
            | "wearItem" | "unwearItem" => self.inventory.packet(cmd, &read()?, self.me.user_id),
            _ => {}
        }
        Ok(Update::None)
    }

    fn sync_class(&mut self) {
        if let Some(class) = self
            .inventory
            .items
            .iter_mut()
            .find(|i| i.pool == ItemPool::Class && same_name(&i.name, &self.class_name))
        {
            class.class_points = Some(self.class_points);
            class.class_rank = Some(rank(self.class_points));
        }
    }

    fn set_boost(&mut self, kind: Boost, secs: i32, now: Instant) {
        self.boosts[kind as usize] = (secs > 0).then(|| now + Duration::from_secs(secs as u64));
    }

    fn balance(&mut self, row: &Value) {
        self.gold = row["intGold"].int().unwrap_or(self.gold);
        self.coins = row["intCoins"].int().unwrap_or(self.coins);
        self.xp = row["intExp"].int().unwrap_or(self.xp);
    }

    fn load(&mut self, row: &Value, now: Instant) {
        self.me.patch(row);
        self.balance(row);
        self.aq = row["intAQ"].n();
        self.char_id = row["CharID"].n();
        self.xp_to_level = row["intExpToLevel"].n();
        self.member = row["iUpgDays"].int().is_some_and(|v| v >= 0);
        self.class_name = row["strClassName"].text().into();
        self.class_points = row["iCP"].n();
        self.gender = row["strGender"].text().into();
        self.inventory.capacity = row["iBagSlots"].n();
        self.inventory.bank_capacity = row["iBankSlots"].n();
        self.inventory.house_capacity = row["iHouseSlots"].n();
        self.progress = Progress::read(row);
        for (field, boost) in [
            ("iBoostXP", Boost::Xp),
            ("iBoostG", Boost::Gold),
            ("iBoostRep", Boost::Rep),
            ("iBoostCP", Boost::ClassPoints),
        ] {
            self.set_boost(boost, row[field].n(), now);
        }
    }

    fn learn_player(&mut self, row: &Value) {
        if let Some(p) = self
            .room
            .players
            .iter_mut()
            .find(|p| p.user_id == row["uid"].n())
        {
            p.patch(&row["data"]);
        }
    }

    fn enter(&mut self, row: &Value) -> Result<(), Error> {
        let mut room = Room {
            id: row["areaId"].int().ok_or(Error::Json)?,
            name: row["areaName"].as_str().ok_or(Error::Json)?.into(),
            file: row["strMapFileName"].text().into(),
            kills: row["intKillCount"].n(),
            custom_entry: row["intType"].n() != 0,
            locks: row["objLock"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(cell, needed)| Some((cell.clone(), needed.int()?)))
                .collect(),
            ..Default::default()
        };
        self.place("Enter", "Spawn");
        self.me.position = None;
        for (_, v) in rows(&row["uoBranch"]) {
            let Some(id) = v["entID"].int() else { continue };
            if id == self.me.user_id {
                self.me.patch(v);
            } else {
                let mut p = RoomPlayer::new(id, v["strUsername"].text());
                p.patch(v);
                room.players.push(p);
            }
        }
        let by_id = |list: &str, field: &str, id| {
            rows(&row[list])
                .find(|(_, v)| v[field].int() == Some(id))
                .map(|(_, v)| v)
                .unwrap_or(&Value::Null)
        };
        for (_, spot) in rows(&row["monmap"]) {
            let Some(id) = spot["MonMapID"].int() else {
                continue;
            };
            let stats = by_id("monBranch", "MonMapID", id);
            let kind = stats["MonID"].int().unwrap_or_else(|| spot["MonID"].n());
            let def = by_id("mondef", "MonID", kind);
            let mut monster = Monster {
                mon_map_id: MonMapId(id),
                monster_id: MonsterId(kind),
                name: def["strMonName"].text().into(),
                race: def["sRace"].text().into(),
                level: stats["iLvl"]
                    .number()
                    .or_else(|| def["iLvl"].number())
                    .unwrap_or(1.),
                cell: spot["strFrame"].text().into(),
                aggressive: spot["bRed"].flag(),
                ..Default::default()
            };
            if stats.is_object() {
                monster.apply(Vitals::deserialize(stats).map_err(|_| Error::Json)?);
            }
            room.monsters.push(monster);
        }
        self.room = room;
        Ok(())
    }

    fn monster_mut(&mut self, id: MonMapId) -> Option<&mut Monster> {
        self.room.monsters.iter_mut().find(|m| m.mon_map_id == id)
    }

    fn update_monster(&mut self, id: MonMapId, vitals: Vitals) {
        if let Some(m) = self.monster_mut(id) {
            let alive = m.available;
            m.apply(vitals);
            if alive && !m.available {
                self.room.kills = self.room.kills.saturating_add(1);
                if self.room.target == Some(id) {
                    self.room.target = None;
                }
            }
        }
    }

    fn tick(
        &mut self,
        monsters: &HashMap<String, Vitals>,
        players: &HashMap<String, Option<Vitals>>,
        changes: &[Option<AuraChange>],
        now: Instant,
    ) {
        for (id, vitals) in monsters {
            if let Ok(id) = id.parse() {
                self.update_monster(MonMapId(id), *vitals);
            }
        }
        for (name, vitals) in players {
            if let Some(v) = vitals
                && let Some(p) = self.player_mut(name)
            {
                p.apply(*v);
            }
        }
        for change in changes.iter().flatten() {
            self.aura(change, now);
        }
    }

    pub fn aura_deadline(&self) -> Option<Instant> {
        self.aura_expiry.map(|(at, _)| at)
    }

    pub fn expire_auras(&mut self, now: Instant) {
        let Some((at, ms)) = self.aura_expiry.filter(|(at, _)| *at <= now) else {
            return;
        };
        let elapsed = ms + (now - at).as_secs_f64() * 1000.;
        self.aura_expiry = None;
        let lists = std::iter::once(&mut self.me.auras)
            .chain(self.room.players.iter_mut().map(|p| &mut p.auras))
            .chain(self.room.monsters.iter_mut().map(|m| &mut m.auras));
        for list in lists {
            list.retain(|a| {
                if let Some(end) = a.expires_at {
                    if end <= elapsed {
                        return false;
                    }
                    schedule(&mut self.aura_expiry, now, elapsed, end);
                }
                true
            });
        }
    }

    fn aura(&mut self, change: &AuraChange, at: Instant) {
        if !matches!(
            change.cmd.as_str(),
            "aura+" | "aura++" | "aura+p" | "aura=" | "aura-" | "aura--"
        ) {
            return;
        }
        let now = now_ms();
        let mut expiry = self.aura_expiry;
        for (kind, id) in targets(&change.targets) {
            let list = match kind {
                TargetType::Monster => self.monster_mut(MonMapId(id)).map(|m| &mut m.auras),
                TargetType::Player if id == self.me.user_id => Some(&mut self.me.auras),
                TargetType::Player => self
                    .room
                    .players
                    .iter_mut()
                    .find(|p| p.user_id == id)
                    .map(|p| &mut p.auras),
            };
            let Some(list) = list else { continue };
            for entry in change.auras.iter().chain(&change.aura) {
                if entry.name.is_empty() {
                    continue;
                }
                let existing = list.iter().position(|a| a.is_named(&entry.name));
                let stack = entry.stack.unwrap_or_default() as i32;
                let duration = entry.duration.unwrap_or_default();
                let end = (duration > 0. && entry.timing != "p").then_some(now + duration * 1000.);
                if change.cmd == "aura=" || change.cmd.starts_with("aura-") {
                    if let Some(i) = existing {
                        if stack > 0 {
                            list[i].stack = stack;
                            if let Some(end) = end {
                                list[i].duration = duration;
                                list[i].expires_at = Some(end);
                                schedule(&mut expiry, at, now, end);
                            }
                        } else if change.cmd != "aura=" {
                            list.remove(i);
                        }
                    }
                    continue;
                }
                if let Some(end) = end {
                    schedule(&mut expiry, at, now, end);
                }
                let prior = existing.map(|i| &list[i]);
                let aura = Aura {
                    name: entry.name.clone(),
                    stack: stack.max(1),
                    icon: entry
                        .icon
                        .as_ref()
                        .or_else(|| prior?.icon.as_ref())
                        .cloned(),
                    value: entry.value.clone(),
                    category: entry
                        .category
                        .as_ref()
                        .or_else(|| prior?.category.as_ref())
                        .cloned(),
                    persistent: entry.persistent,
                    duration,
                    expires_at: end,
                };
                if let Some(i) = existing {
                    list[i] = aura;
                } else {
                    list.push(aura);
                }
            }
        }
        self.aura_expiry = expiry;
    }
}

fn schedule(next: &mut Option<(Instant, f64)>, at: Instant, now: f64, end: f64) {
    if next.is_none_or(|(_, first)| end < first)
        && let Ok(delay) = Duration::try_from_secs_f64((end - now) / 1000.)
        && let Some(when) = at.checked_add(delay)
    {
        *next = Some((when, end));
    }
}

fn decode<'a, T: serde::Deserialize<'a>>(raw: &'a RawValue) -> Result<T, Error> {
    serde_json::from_str(raw.get()).map_err(|_| Error::Json)
}

impl RoomPlayer {
    fn new(user_id: i32, name: &str) -> Self {
        Self {
            user_id,
            username: name.into(),
            name: name.into(),
            ..Default::default()
        }
    }
    fn patch(&mut self, row: &Value) {
        if let Some(row) = row.as_object() {
            for (key, value) in row {
                self.field(key, value);
            }
        }
    }
    fn field(&mut self, key: &str, v: &Value) {
        match key {
            "strUsername" if !v.text().is_empty() => {
                self.username = v.text().into();
                self.name = self.username.clone();
            }
            "strFrame" if !v.text().is_empty() => self.cell = v.text().into(),
            "strPad" if !v.text().is_empty() => self.pad = v.text().into(),
            "tx" | "ty" if v.number().is_some() => {
                let pos = self.position.get_or_insert_default();
                if key == "tx" {
                    pos.x = v.number().unwrap_or(0.);
                } else {
                    pos.y = v.number().unwrap_or(0.);
                }
            }
            "afk" => self.afk = v.flag(),
            "intLevel" => self.level = v.number().unwrap_or(self.level),
            "intHP" => self.hp = v.number().unwrap_or(self.hp),
            "intHPMax" => self.max_hp = v.number().unwrap_or(self.max_hp),
            "intMP" => self.mp = v.number().unwrap_or(self.mp),
            "intMPMax" => self.max_mp = v.number().unwrap_or(self.max_mp),
            "intState" => self.state = v.int().and_then(State::from_game),
            _ => {}
        }
    }
    fn apply(&mut self, v: Vitals) {
        if let Some(hp) = v.hp {
            self.hp = hp.into();
        }
        if let Some(mp) = v.mp {
            self.mp = mp.into();
        }
        if let Some(hp) = v.max_hp {
            self.max_hp = hp.into();
        }
        if let Some(mp) = v.max_mp {
            self.max_mp = mp.into();
        }
        if let Some(state) = v.combat_state() {
            self.state = Some(state);
        } else if v.may_revive() && self.state == Some(State::Dead) {
            self.state = Some(State::Idle);
        }
    }
}

impl Monster {
    fn apply(&mut self, v: Vitals) {
        if let Some(max) = v.max_hp {
            self.max_hp = max.into();
        }
        let state = v.combat_state();
        if state == Some(State::Dead) {
            self.hp = 0.;
        } else if let Some(hp) = v.hp {
            self.hp = hp.into();
            self.max_hp = self.max_hp.max(self.hp);
        } else if self.hp <= 0. && state.is_some() {
            self.hp = self.max_hp.max(1.);
        }
        if state.is_some_and(|s| s != State::Combat) {
            self.auras.clear();
        }
        self.available = self.hp > 0.;
        self.state = state.or(self.state);
        if self.available && matches!(self.state, None | Some(State::Dead)) {
            self.state = Some(State::Idle);
        }
    }
}

impl Faction {
    fn read(row: &Value) -> Option<Self> {
        let rep = row["iRep"].n();
        Some(Self {
            faction_id: row["FactionID"].int()?,
            name: row["sName"].text().into(),
            rep,
            rank: rank(rep),
        })
    }
}

pub fn rank(rep: i32) -> i32 {
    1 + [
        900, 3600, 10000, 22500, 44100, 78400, 129600, 202500, 302500,
    ]
    .partition_point(|n| *n <= rep) as i32
}
