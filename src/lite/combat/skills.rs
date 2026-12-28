use mira_protocol::model::combat::Skill;
use std::time::{Duration, Instant};

use mira_protocol::{
    flex,
    state::world::{Character, MonsterSpawn, SkillDefinition, SkillTarget, World},
    wire::encode::{self, Aim},
};
use serde_json::Value as Json;

use super::{
    BridgeError, Combat, Value, integer, object,
    rows::{aura_rows, number},
};

const GLOBAL_MS: u32 = 1500;
const SKILL_GAP: Duration = Duration::from_millis(700);
const AUTO_GAP: Duration = Duration::from_millis(300);
const BACKOFF_STEP: Duration = Duration::from_millis(300);
const MAX_BACKOFF: Duration = Duration::from_millis(2400);
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const POTION_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
struct Use {
    at: Instant,
    cooldown: u32,
}

struct Pending {
    action: u8,
    sent: Use,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct Clock {
    last: Option<Use>,
    pending: Option<Pending>,
}

impl Clock {
    pub(super) fn expiry(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.expires)
    }

    pub(super) fn expire(&mut self, slot: usize, now: Instant) {
        if let Some(pending) = self.pending.take_if(|p| p.expires <= now)
            && slot != Skill::ITEM_SLOT
        {
            self.last = Some(pending.sent);
        }
    }

    fn until(&self, c: &Character) -> Option<Instant> {
        let last = self.pending.as_ref().map(|p| p.sent).or(self.last)?;
        Some(last.at + c.scaled(last.cooldown))
    }
}

fn millis(until: Option<Instant>, now: Instant) -> u32 {
    until.map_or(0, |end| {
        end.saturating_duration_since(now)
            .as_nanos()
            .div_ceil(1_000_000)
            .min(i32::MAX as u128) as u32
    })
}

impl Combat {
    pub(super) fn warning(&mut self, message: &str, now: Instant) {
        let message = message.to_ascii_lowercase();
        if ["too soon", "slow down", "spamming"]
            .iter()
            .any(|&s| message.contains(s))
        {
            self.backoff = Some((now, (self.extra_gap(now) + BACKOFF_STEP).min(MAX_BACKOFF)));
        }
    }

    fn extra_gap(&self, now: Instant) -> Duration {
        let Some((since, extra)) = self.backoff else {
            return Duration::ZERO;
        };
        let quiet = now.saturating_duration_since(since).as_secs() / 60;
        extra.saturating_sub(BACKOFF_STEP.saturating_mul(quiet.try_into().unwrap_or(u32::MAX)))
    }

    fn global_until(&self, world: &World) -> Option<Instant> {
        self.last_skill
            .map(|at| at + world.character.scaled(GLOBAL_MS))
    }

    pub(super) fn global_remaining(&self, world: &World, now: Instant) -> u32 {
        millis(self.global_until(world), now)
    }

    fn ready_at(&self, world: &World, slot: usize, now: Instant) -> Instant {
        let extra = self.extra_gap(now);
        let paced = if slot == 0 {
            // Leave a window for a skill before the next auto restarts its wait.
            self.last_auto
                .map(|at| at + SKILL_GAP)
                .max(self.last_skill)
                .map(|at| at + AUTO_GAP + extra)
        } else {
            self.last_skill
                .max(self.last_auto)
                .map(|at| at + SKILL_GAP + extra)
                .max(self.global_until(world))
        };
        self.clocks[slot]
            .until(&world.character)
            .max(paced)
            .unwrap_or(now)
    }

    pub(super) fn remaining(&self, world: &World, slot: usize, now: Instant) -> u32 {
        if world.character.skills[slot].is_none() {
            return 0;
        }
        millis(Some(self.ready_at(world, slot, now)), now)
    }

    fn castable(
        &self,
        world: &World,
        slot: usize,
        target: Option<&MonsterSpawn>,
        ignore_target: bool,
        now: Instant,
    ) -> bool {
        let c = &world.character;
        let Some(skill) = &c.skills[slot] else {
            return false;
        };
        let Some(me) = world.me() else { return false };
        if !me.vitals.alive()
            || skill.locked
            || self.clocks[slot].pending.is_some()
            || slot == Skill::ITEM_SLOT && (c.item.is_none() || c.consumable_locked(now))
        {
            return false;
        }
        let cost = (f64::from(skill.mana) * c.mana_rate.unwrap_or(1.0)).round();
        if cost > f64::from(me.vitals.mp.unwrap_or_default())
            || skill.pet.as_ref().is_some_and(|tag| !c.pet.contains(tag))
        {
            return false;
        }
        if let Some(needed) = skill.spirit
            && !me.auras.applied.iter().any(|a| {
                a.name == "Spirit Power"
                    && flex::float(&a.value).is_ok_and(|v| v >= f64::from(needed))
            })
        {
            return false;
        }
        ignore_target
            || skill.target != SkillTarget::Hostile
            || target.is_some_and(|m| race_matches(skill, m))
    }

    pub(super) fn ready(
        &self,
        world: &World,
        slot: usize,
        ignore_target: bool,
        now: Instant,
    ) -> bool {
        self.ready_at(world, slot, now) <= now
            && self.castable(world, slot, world.target(), ignore_target, now)
            && blocked_slots(world, now) & (1 << slot) == 0
    }

    pub(super) fn schedule_auto(&mut self, world: &World, now: Instant) {
        self.next_auto = None;
        let target = world.target();
        if !world.alive() || target.is_none() {
            self.stop_auto();
            return;
        }
        let Some(skill) = &world.character.skills[0] else {
            return;
        };
        if !self.castable(world, 0, target, false, now) {
            return;
        }
        let mut at = self.ready_at(world, 0, now).max(now);
        if let Some(me) = world.me() {
            for aura in me
                .auras
                .applied
                .iter()
                .filter(|a| a.disables() || a.locks(&skill.name))
            {
                let Some(end) = aura.expires else { return };
                at = at.max(end);
            }
        }
        self.next_auto = Some(at);
    }

    pub(super) fn snapshot(&self, world: &World, args: &[Value], now: Instant) -> Value {
        let Some(me) = world.me() else {
            return Value::Null;
        };
        let [player_auras, target_auras, allies, mask] = args else {
            return Value::Null;
        };
        if world.character.skills.iter().all(Option::is_none) {
            return Value::Null;
        }
        let mask = integer(mask).unwrap_or_default();
        let blocked = blocked_slots(world, now);
        let target = world.target();
        let skills = world
            .character
            .skills
            .iter()
            .enumerate()
            .map(|(i, skill)| {
                if mask & (1 << i) == 0 || skill.is_none() {
                    return Value::Null;
                }
                object([
                    (
                        "cooldown",
                        Value::Number(f64::from(self.remaining(world, i, now))),
                    ),
                    (
                        "castable",
                        Value::Bool(
                            blocked & (1 << i) == 0 && self.castable(world, i, target, false, now),
                        ),
                    ),
                ])
            })
            .collect();
        let target = target
            .filter(|_| *target_auras == Value::Bool(true))
            .map_or(Value::Null, |m| {
                object([("auras", aura_rows(&m.auras, now))])
            });
        let allies = if *allies == Value::Bool(true) {
            Value::List(
                world
                    .players()
                    .filter(|p| p.id != me.id && world.here(&p.cell) && p.vitals.alive())
                    .map(|p| {
                        object([
                            ("hp", number(p.vitals.hp)),
                            ("maxHp", number(p.vitals.max_hp)),
                        ])
                    })
                    .collect(),
            )
        } else {
            Value::Null
        };
        object([
            ("hp", number(me.vitals.hp)),
            ("maxHp", number(me.vitals.max_hp)),
            ("mp", number(me.vitals.mp)),
            ("maxMp", number(me.vitals.max_mp)),
            (
                "auras",
                if *player_auras == Value::Bool(true) {
                    aura_rows(&me.auras, now)
                } else {
                    Value::Null
                },
            ),
            ("target", target),
            ("allies", allies),
            ("skills", Value::List(skills)),
        ])
    }

    pub(super) fn cast(
        &mut self,
        world: &mut World,
        slot: usize,
        force: bool,
        now: Instant,
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Result<Option<u8>, BridgeError> {
        let Some(skill) = &world.character.skills[slot] else {
            return Ok(None);
        };
        if !self.ready(world, slot, force, now) {
            return Ok(None);
        }
        let aims = targets(world, skill);
        if aims.len() < skill.min_targets {
            return Ok(None);
        }
        let action = self.next_action;
        let item = world.character.item.filter(|_| slot == Skill::ITEM_SLOT);
        send(encode::gar(action, &skill.reference, &aims, item))?;
        if force
            && world.target().is_none()
            && let Some(Aim::Monster(id)) = aims.first()
        {
            world.target = Some(*id);
        }
        self.next_action = if action == 250 { 0 } else { action + 1 };
        if slot == 0 {
            self.last_auto = Some(now);
        } else {
            self.last_skill = Some(now);
        }
        self.clocks[slot].pending = Some(Pending {
            action,
            sent: Use {
                at: now,
                cooldown: skill.cooldown,
            },
            expires: now
                + if slot == Skill::ITEM_SLOT {
                    POTION_TIMEOUT
                } else {
                    REPLY_TIMEOUT
                },
        });
        if skill.target == SkillTarget::Hostile {
            self.auto = true;
        }
        if self.auto {
            self.schedule_auto(world, now);
        }
        Ok(Some(action))
    }

    pub(super) fn settle(&mut self, world: &World, result: &Json, now: Instant) {
        let Some(id) = world.player_id() else { return };
        let accepted = match flex::int::<_, i32>(&result["iRes"]) {
            Ok(1) => true,
            Ok(0) => false,
            _ => return,
        };
        let detail = result.get("actionResult").unwrap_or(result);
        let caster = detail["cInf"]
            .as_str()
            .and_then(|s| s.rsplit('>').next())
            .and_then(|s| s.strip_prefix("p:"))
            .and_then(|s| s.parse().ok());
        if caster != Some(id.0) || detail["typ"] == "d" {
            return;
        }
        let action = if accepted {
            &detail["actID"]
        } else {
            &result["actID"]
        };
        let Ok(action) = flex::int::<_, u8>(action) else {
            return;
        };
        for (slot, clock) in self.clocks.iter_mut().enumerate() {
            let Some(pending) = clock.pending.take_if(|p| p.action == action) else {
                continue;
            };
            let trip = now.saturating_duration_since(pending.sent.at);
            let at = if slot == 0 {
                now - trip.min(Duration::from_millis(100))
            } else if accepted {
                pending.sent.at + (trip / 2).max(Duration::from_millis(20))
            } else {
                return;
            };
            clock.last = Some(Use { at, ..pending.sent });
            return;
        }
    }
}

fn blocked_slots(world: &World, now: Instant) -> u8 {
    let Some(me) = world.me() else { return u8::MAX };
    let mut blocked = 0;
    for aura in &me.auras.applied {
        if aura.expires.is_some_and(|end| end <= now) {
            continue;
        }
        if aura.disables() {
            return u8::MAX;
        }
        if aura.name == "Skill Locked" {
            for (i, skill) in world.character.skills.iter().enumerate() {
                if skill.as_ref().is_some_and(|s| aura.locks(&s.name)) {
                    blocked |= 1 << i;
                }
            }
        }
    }
    blocked
}

fn race_matches(skill: &SkillDefinition, monster: &MonsterSpawn) -> bool {
    skill
        .race
        .as_ref()
        .is_none_or(|race| race.eq_ignore_ascii_case(&monster.definition.race))
}

fn targets(world: &World, skill: &SkillDefinition) -> Vec<Aim> {
    let Some(me) = world.me() else {
        return Vec::new();
    };
    let max = skill
        .toggle
        .as_ref()
        .filter(|(name, _)| me.auras.applied.iter().any(|a| a.name == *name))
        .map_or(skill.max_targets, |(_, limit)| *limit);
    let mut aims = Vec::new();
    let mut others = Vec::new();
    match skill.target {
        SkillTarget::SelfOnly => aims.push(Aim::Player(me.id)),
        SkillTarget::Friendly => {
            aims.push(Aim::Player(me.id));
            if max > 1 {
                for p in world
                    .players()
                    .filter(|p| p.id != me.id && world.here(&p.cell) && p.vitals.alive())
                {
                    others.push((p.vitals.hp, Aim::Player(p.id)));
                }
            }
        }
        SkillTarget::Hostile => {
            if let Some(m) = world.target().filter(|m| race_matches(skill, m)) {
                aims.push(Aim::Monster(m.id));
            }
            if max > aims.len() {
                for m in world.monsters().iter().filter(|m| {
                    Some(m.id) != world.target
                        && m.alive()
                        && world.here(&m.cell)
                        && race_matches(skill, m)
                }) {
                    others.push((m.vitals.hp, Aim::Monster(m.id)));
                }
            }
        }
    }
    others.sort_by_key(|(hp, _)| *hp);
    aims.extend(
        others
            .into_iter()
            .take(max.saturating_sub(aims.len()))
            .map(|(_, target)| target),
    );
    aims.truncate(max);
    aims
}
