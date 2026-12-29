use std::collections::BTreeMap;

use serde_json::Value;

use super::{Checked, Events, Fields, WorldEvent, rows};
use crate::{
    ItemId,
    encode::{AUTO_ATTACK_SLOT, Boost, CONSUMABLE_SLOT},
    flex,
};

#[derive(Default)]
pub struct Boosts {
    ends: [Option<i64>; 4],
}

impl Boosts {
    pub fn expires_ms(&self, boost: Boost) -> Option<i64> {
        self.ends[boost as usize]
    }

    pub fn remaining_ms(&self, boost: Boost, now_ms: i64) -> i64 {
        self.expires_ms(boost)
            .map_or(0, |end| end.saturating_sub(now_ms).max(0))
    }

    fn set(&mut self, boost: Boost, seconds: u32, now_ms: i64, out: &mut Events) {
        let end = (seconds > 0).then(|| now_ms.saturating_add(i64::from(seconds) * 1000));
        if self.expires_ms(boost) != end {
            self.ends[boost as usize] = end;
            out.push(WorldEvent::BoostChanged(boost));
        }
    }

    pub(super) fn load(&mut self, data: &Value, now_ms: i64, out: &mut Events) -> Checked {
        for (key, kind) in [
            ("iBoostXP", Boost::Experience),
            ("iBoostG", Boost::Gold),
            ("iBoostRep", Boost::Reputation),
            ("iBoostCP", Boost::ClassPoints),
        ] {
            if let Some(seconds) = data.num(key)? {
                self.set(kind, seconds, now_ms, out);
            }
        }
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        cmd: &str,
        data: &Value,
        now_ms: i64,
        out: &mut Events,
    ) -> Checked {
        let boost = match cmd {
            "xpboost" => Boost::Experience,
            "gboost" => Boost::Gold,
            "repboost" => Boost::Reputation,
            "cpboost" => Boost::ClassPoints,
            _ => unreachable!(),
        };
        let seconds = match data.text("op") {
            "+" => data.required("iSecsLeft")?,
            "-" => 0,
            _ => return Err("op"),
        };
        self.set(boost, seconds, now_ms, out);
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct Skill {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub cooldown_ms: u32,
    pub old_cd: Option<u32>,
    pub mana: i32,
    pub spirit: Option<i32>,
    pub required_pet: Option<String>,
    pub target: String,
    pub max_targets: u32,
    pub min_targets: u32,
    pub range: u32,
    pub unlocked: bool,
    pub auto: bool,
    pub locked: bool,
    pub skill_lock: bool,
    pub filter: String,
    pub item: Option<ItemId>,
    pub icon: String,
    pub animation: String,
    pub effect: String,
    pub spell: String,
    pub damage: f64,
    pub cast_ms: u32,
    pub last_use_ms: Option<i64>,
    cast: Option<Cast>,
}

#[derive(Debug)]
struct Cast {
    id: i64,
    previous: Option<i64>,
}

impl Skill {
    pub fn base_cooldown_ms(&self) -> u32 {
        self.old_cd.unwrap_or(self.cooldown_ms)
    }

    fn patch(&mut self, data: &Value) -> Checked {
        self.cooldown_ms = data.num("cd")?.unwrap_or(self.cooldown_ms);
        self.old_cd = data.num("OldCD")?.or(self.old_cd);
        self.mana = data.num("mp")?.unwrap_or(self.mana);
        self.spirit = data.num("sp")?.or(self.spirit);
        if data["pet"].is_null()
            && let Some(pet) = data["checkPet"].as_str()
        {
            self.required_pet = Some(pet.to_owned());
        }
        self.range = data.num("range")?.unwrap_or(self.range);
        self.cast_ms = data.num("ct")?.unwrap_or(self.cast_ms);
        self.damage = flex::opt_float(&data["damage"])
            .map_err(|_| "damage")?
            .unwrap_or(self.damage);
        self.min_targets = data.num("tgtMin")?.unwrap_or(1);
        self.max_targets = data.num("tgtMax")?.unwrap_or(1);
        self.unlocked = data.flag("isOK")?.unwrap_or(self.unlocked);
        self.auto = data.flag("auto")?.unwrap_or(self.auto);
        self.locked = data.flag("lock")?.unwrap_or(self.locked);
        self.skill_lock = data.flag("skillLock")?.unwrap_or(self.skill_lock);
        if let Some(arg) = data.get("sArg1") {
            self.item = flex::int::<_, i64>(arg)
                .ok()
                .filter(|&id| id > 0)
                .map(ItemId);
        }
        for (key, field) in [
            ("tgt", &mut self.target),
            ("filter", &mut self.filter),
            ("icon", &mut self.icon),
            ("anim", &mut self.animation),
            ("fx", &mut self.effect),
            ("strl", &mut self.spell),
        ] {
            if let Some(value) = data[key].as_str() {
                value.clone_into(field);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Skills {
    pub active: BTreeMap<String, Skill>,
    pub stats: BTreeMap<String, f64>,
    pub gcd_until_ms: Option<i64>,
    pub consumable_pending_since: Option<i64>,
}

impl Skills {
    pub(super) fn equip_consumable(&mut self, item: ItemId, now_ms: i64) {
        if let Some(skill) = self.active.get_mut(CONSUMABLE_SLOT) {
            skill.item = Some(item);
            self.consumable_pending_since = Some(now_ms);
        }
    }

    pub fn haste(&self) -> f64 {
        self.stats
            .get("$tha")
            .copied()
            .unwrap_or(0.0)
            .clamp(-1.0, 0.5)
    }

    fn hasted_ms(&self, base: u32) -> i64 {
        (f64::from(base) * (1.0 - self.haste())).round() as i64
    }

    pub fn cooldown_ms(&self, slot: &str) -> Option<i64> {
        Some(self.hasted_ms(self.active.get(slot)?.base_cooldown_ms()))
    }

    pub fn gcd_ms(&self) -> i64 {
        self.hasted_ms(1500)
    }

    fn own_cooldown_until_ms(&self, skill: &Skill) -> Option<i64> {
        skill
            .last_use_ms
            .map(|start| start.saturating_add(self.hasted_ms(skill.base_cooldown_ms())))
    }

    pub fn cooldown_until_ms(&self, skill: &Skill) -> Option<i64> {
        let own = self.own_cooldown_until_ms(skill);
        if skill.auto {
            own
        } else {
            own.max(self.gcd_until_ms)
        }
    }

    pub fn cooling(&self, slot: &str, now_ms: i64) -> bool {
        self.active
            .get(slot)
            .and_then(|s| self.own_cooldown_until_ms(s))
            .is_some_and(|end| now_ms < end)
    }

    pub fn ready(&self, slot: &str, now_ms: i64) -> bool {
        self.active.get(slot).is_some_and(|skill| {
            skill.unlocked
                && !skill.locked
                && !skill.skill_lock
                && self
                    .cooldown_until_ms(skill)
                    .is_none_or(|end| now_ms >= end)
        })
    }

    pub(super) fn cast(&mut self, slot: &str, id: i64, now_ms: i64) {
        for skill in self.active.values_mut() {
            if skill.cast.as_ref().is_some_and(|cast| cast.id == id) {
                skill.cast = None;
            }
        }
        let expired = !self.cooling(slot, now_ms);
        if let Some(skill) = self.active.get_mut(slot) {
            if expired && skill.last_use_ms.is_some() {
                skill.old_cd = None;
            }
            skill.cast = Some(Cast {
                id,
                previous: skill.last_use_ms.replace(now_ms),
            });
            if !skill.auto {
                self.gcd_until_ms = Some(now_ms.saturating_add(self.gcd_ms()));
            }
        }
    }

    pub(super) fn settle(&mut self, id: i64, result: i32) {
        for skill in self.active.values_mut() {
            if let Some(cast) = skill.cast.take_if(|cast| cast.id == id) {
                if result == 0 {
                    skill.last_use_ms = cast.previous;
                }
                return;
            }
        }
    }

    pub(super) fn update(
        &mut self,
        cmd: &str,
        data: &Value,
        now_ms: i64,
        out: &mut Events,
    ) -> Checked {
        match cmd {
            "stu" => {
                for (key, value) in data["sta"].as_object().ok_or("sta")? {
                    match flex::opt_float(value) {
                        Ok(Some(n)) => {
                            self.stats.insert(key.clone(), n);
                        }
                        Ok(None) => {}
                        Err(_) => out.push(WorldEvent::Malformed("stat")),
                    }
                }
            }
            "sAct" => {
                let actions = &data["actions"];
                if !actions["active"].is_array() {
                    return Err("actions.active");
                }
                let mut active = BTreeMap::new();
                if let Some(item) = self.active.remove(CONSUMABLE_SLOT) {
                    active.insert(CONSUMABLE_SLOT.into(), item);
                }
                rows(actions, "active", out, |_, row, _| {
                    let slot = row.text("ref");
                    if slot.is_empty() {
                        return Err("ref");
                    }
                    if slot == CONSUMABLE_SLOT && active.contains_key(slot) {
                        return Ok(());
                    }
                    let mut skill = Skill {
                        name: row.text("nam").into(),
                        kind: row.text("typ").into(),
                        description: row.text("desc").into(),
                        unlocked: true,
                        auto: slot == AUTO_ATTACK_SLOT,
                        ..Skill::default()
                    };
                    skill.patch(row)?;
                    if let Some(prev) = self.active.remove(slot).filter(|s| s.name == skill.name) {
                        skill.last_use_ms = prev.last_use_ms;
                        skill.cast = prev.cast;
                    }
                    active.insert(slot.into(), skill);
                    Ok(())
                });
                self.active = active;
            }
            "seia" => {
                self.consumable_pending_since = None;
                if data.required::<i32>("iRes")? != 1 {
                    return Ok(());
                }
                if !data["o"].is_object() {
                    return Err("seia.o");
                }
                let cooling = self.cooling(CONSUMABLE_SLOT, now_ms);
                if let Some(skill) = self.active.get_mut(CONSUMABLE_SLOT) {
                    if cooling {
                        skill.old_cd.get_or_insert(skill.cooldown_ms);
                    } else {
                        skill.old_cd = None;
                        skill.last_use_ms = None;
                    }
                    skill.patch(&data["o"])?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
