use crate::model::combat::Skill;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::int;
use crate::{ItemId, flex, state::RANK_THRESHOLDS};

#[derive(Debug, Default)]
pub struct Character {
    pub initialized: bool,
    pub char_id: Option<i64>,
    pub guild: Option<String>,
    pub gender: String,
    pub experience: Option<i64>,
    pub experience_to_level: Option<i64>,
    pub stats: Value,
    pub gold: Option<i64>,
    pub coins: Option<i64>,
    pub member: Option<bool>,
    pub membership_days: Option<i32>,
    pub aq_upgrade: Option<i32>,
    pub rank: Option<i32>,
    pub haste: f64,
    pub mana_rate: Option<f64>,
    pub skills: [Option<SkillDefinition>; Skill::COUNT],
    pub item: Option<ItemId>,
    item_lock: ItemLock,
    pub pet: String,
    points: i64,
    boosts: [Option<Instant>; 4],
}

#[derive(Debug, Default)]
enum ItemLock {
    #[default]
    Ready,
    Pending(Instant),
    Refused,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SkillTarget {
    Hostile,
    Friendly,
    SelfOnly,
}

#[derive(Debug)]
pub struct SkillDefinition {
    pub wire: Value,
    pub reference: String,
    pub name: String,
    pub target: SkillTarget,
    pub cooldown: u32,
    pub mana: i32,
    pub spirit: Option<i32>,
    pub locked: bool,
    pub max_targets: usize,
    pub min_targets: usize,
    pub race: Option<String>,
    pub pet: Option<String>,
    pub toggle: Option<(String, usize)>,
}

impl SkillDefinition {
    fn from_wire(value: Value) -> Option<Self> {
        let reference = value["ref"].as_str()?;
        if reference.is_empty() || !reference.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        Some(Self {
            reference: reference.into(),
            name: value["nam"].as_str().unwrap_or_default().into(),
            target: match value["tgt"].as_str() {
                Some("s") => SkillTarget::SelfOnly,
                Some("f") => SkillTarget::Friendly,
                _ => SkillTarget::Hostile,
            },
            cooldown: int(&value["cd"]).unwrap_or_default(),
            mana: int(&value["mp"]).unwrap_or_default(),
            spirit: int(&value["sp"]),
            locked: !flex::bool(&value["isOK"]).unwrap_or(true)
                || flex::bool(&value["skillLock"]).unwrap_or(false)
                || flex::bool(&value["lock"]).unwrap_or(false),
            max_targets: int(&value["tgtMax"]).unwrap_or(1),
            min_targets: int(&value["tgtMin"]).unwrap_or(1),
            race: value["filter"].as_str().map(str::to_owned),
            pet: value["checkPet"]
                .as_str()
                .filter(|_| value["pet"].is_null())
                .map(str::to_owned),
            toggle: value["toggleAoe"]
                .as_str()
                .zip(int(&value["toggleAoeLimit"]))
                .map(|(name, limit)| (name.to_owned(), limit)),
            wire: value,
        })
    }
}

const BOOSTS: [(&str, &str, &str); 4] = [
    ("gold", "gboost", "iBoostG"),
    ("xp", "xpboost", "iBoostXP"),
    ("rep", "repboost", "iBoostRep"),
    ("class", "cpboost", "iBoostCP"),
];

fn boost_end(now: Instant, seconds: &Value) -> Option<Instant> {
    now.checked_add(Duration::from_secs(int(seconds)?))
}

impl Character {
    pub fn set_consumable(&mut self, item: Option<ItemId>, now: Instant) {
        self.item = item;
        self.item_lock = match item {
            Some(_) => ItemLock::Pending(now + Duration::from_secs(5)),
            None => ItemLock::Ready,
        };
    }

    pub fn consumable_locked(&self, now: Instant) -> bool {
        match self.item_lock {
            ItemLock::Ready => false,
            ItemLock::Pending(until) => now < until,
            ItemLock::Refused => true,
        }
    }

    pub fn boosted(&self, name: &str, now: Instant) -> bool {
        BOOSTS
            .iter()
            .position(|(kind, _, _)| name.contains(kind))
            .is_some_and(|i| self.boosts[i].is_some_and(|end| end > now))
    }

    pub fn scaled(&self, milliseconds: u32) -> Duration {
        Duration::from_millis(
            (f64::from(milliseconds) * (1.0 - self.haste.clamp(-1.0, 0.5))).round() as u64,
        )
    }

    fn set_points(&mut self, points: i64) {
        self.points = points;
        self.rank = Some(1 + RANK_THRESHOLDS.partition_point(|&floor| floor <= points) as i32);
    }

    pub(super) fn load(&mut self, data: &Value, now: Instant) {
        self.initialized = true;
        self.experience = int(&data["intExp"]).or(self.experience);
        self.experience_to_level = int(&data["intExpToLevel"]).or(self.experience_to_level);
        self.char_id = int(&data["CharID"]).or(self.char_id);
        self.membership_days = int(&data["iUpgDays"]).or(self.membership_days);
        self.member = self.membership_days.map(|days| days >= 0).or(self.member);
        self.aq_upgrade = int(&data["intAQ"]).or(self.aq_upgrade);
        if let Some(gender) = data["strGender"].as_str() {
            gender.clone_into(&mut self.gender);
        }
        if data.get("guild").is_some() {
            self.guild = data["guild"]["Name"].as_str().map(str::to_owned);
        }
        if let Some(meta) = data["eqp"][crate::EquipmentSlot::PET.0]["sMeta"].as_str() {
            meta.clone_into(&mut self.pet);
        }
        if let Some(points) = int(&data["iCP"]) {
            self.set_points(points);
        }
        self.rank = int(&data["iRank"]).or(self.rank);
        self.update("balance", data, now);
        for (i, (_, _, key)) in BOOSTS.iter().enumerate() {
            if let Some(seconds) = data.get(*key) {
                self.boosts[i] = boost_end(now, seconds);
            }
        }
    }

    pub(super) fn update(&mut self, cmd: &str, body: &Value, now: Instant) {
        match cmd {
            "balance" => {
                self.gold = int(&body["intGold"]).or(self.gold);
                self.coins = int(&body["intCoins"]).or(self.coins);
            }
            "sellItem" => {
                let purse = if flex::bool(&body["bCoins"]).unwrap_or(false) {
                    self.coins.as_mut()
                } else {
                    self.gold.as_mut().filter(|gold| **gold < 100_000_000)
                };
                if let (Some(balance), Some(amount)) = (purse, int::<i64>(&body["intAmount"]))
                    && amount > 0
                {
                    *balance = balance.saturating_add(amount);
                }
            }
            "enhanceItemShop" => {
                if let (Some(gold), Some(cost)) = (&mut self.gold, int::<i64>(&body["iCost"]))
                    && cost > 0
                {
                    *gold = gold.saturating_sub(cost).max(0);
                }
            }
            "levelUp" => {
                self.experience = int(&body["xp"]).or(self.experience);
                self.experience_to_level = int(&body["intExpToLevel"]).or(self.experience_to_level);
            }
            "addGoldExp" => {
                if let Some(xp) = &mut self.experience {
                    *xp = xp.saturating_add(int(&body["intExp"]).unwrap_or(0));
                }
                if let Some(gold) = &mut self.gold {
                    *gold = gold.saturating_add(int(&body["intGold"]).unwrap_or(0));
                }
                if let Some(points) = int(&body["iCP"]) {
                    self.set_points(self.points.saturating_add(points));
                }
            }
            "updateClass" => {
                if let Some(points) = int(&body["iCP"]) {
                    self.set_points(points);
                }
                self.skills[..Skill::ITEM_SLOT].fill_with(|| None);
            }
            "stu" => {
                let stats = &body["sta"];
                if let Some(patch) = stats.as_object() {
                    if let Some(current) = self.stats.as_object_mut() {
                        current.extend(patch.clone());
                    } else {
                        self.stats = stats.clone();
                    }
                }
                if let Ok(haste) = flex::float(&stats["$tha"])
                    && haste.is_finite()
                {
                    self.haste = haste;
                }
                if let Ok(rate) = flex::float(&stats["$cmc"])
                    && rate.is_finite()
                {
                    self.mana_rate = Some(rate);
                }
            }
            "sAct" => {
                let Some(items) = body["actions"]["active"].as_array() else {
                    return;
                };
                self.skills[..Skill::ITEM_SLOT].fill_with(|| None);
                for (index, value) in items.iter().enumerate() {
                    let Some(skill) = SkillDefinition::from_wire(value.clone()) else {
                        continue;
                    };
                    let slot = match skill.reference.as_str() {
                        "aa" => 0,
                        "a1" => 1,
                        "a2" => 2,
                        "a3" => 3,
                        "a4" => 4,
                        "i1" => Skill::ITEM_SLOT,
                        _ => index,
                    };
                    if slot == Skill::ITEM_SLOT {
                        if self.item.is_some() && self.skills[Skill::ITEM_SLOT].is_some() {
                            continue;
                        }
                        self.item = int(&value["sArg1"]).filter(|&id| id > 0).map(ItemId);
                    }
                    if let Some(at) = self.skills.get_mut(slot) {
                        *at = Some(skill);
                    }
                }
            }
            "seia" => {
                let item = int(&body["ItemID"])
                    .or_else(|| int(&body["o"]["sArg1"]))
                    .filter(|&id| id > 0)
                    .map(ItemId);
                if let (Some(expected), Some(reply)) = (self.item, item)
                    && expected != reply
                {
                    return;
                }
                if int::<i32>(&body["iRes"]) == Some(1) && body["o"].is_object() {
                    self.item_lock = ItemLock::Ready;
                    self.item = self.item.or(item);
                    let slot = &mut self.skills[Skill::ITEM_SLOT];
                    if let Some(skill) = slot
                        && let (Some(existing), Some(patch)) =
                            (skill.wire.as_object_mut(), body["o"].as_object())
                    {
                        for key in ["tgtMax", "tgtMin", "auras"] {
                            existing.remove(key);
                        }
                        for (key, value) in patch {
                            if !matches!(key.as_str(), "nam" | "ref" | "desc" | "typ") {
                                existing.insert(key.clone(), value.clone());
                            }
                        }
                        *slot = SkillDefinition::from_wire(skill.wire.take());
                    }
                } else {
                    // The five-second timeout applies only to a missing reply.
                    self.item_lock = ItemLock::Refused;
                }
            }
            _ => {
                if let Some(i) = BOOSTS.iter().position(|(_, name, _)| *name == cmd) {
                    self.boosts[i] = if body["op"] == "+" {
                        boost_end(now, &body["iSecsLeft"])
                    } else {
                        None
                    };
                }
            }
        }
    }
}
