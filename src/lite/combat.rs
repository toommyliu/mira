mod movement;
mod skills;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use mira_protocol::{
    MonMapId, flex,
    model::combat::Skill,
    state::world::{World, respawn_ids},
    wire::encode,
};
use serde_json::Value as Json;

use crate::bridge::{BridgeError, Value};

use crate::bridge::rows::{self, integer, matches, object, text};
use skills::Clock;

const RESPAWN_DELAY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Combat {
    next_action: u8,
    clocks: [Clock; Skill::COUNT],
    last_skill: Option<Instant>,
    last_auto: Option<Instant>,
    backoff: Option<(Instant, Duration)>,
    auto: bool,
    next_auto: Option<Instant>,
    reply_due: Option<Instant>,
    respawn: Respawn,
    spawn: Option<(String, String)>,
    aggro: Vec<MonMapId>,
    walk_speed: Option<u32>,
}

#[derive(Default)]
enum Respawn {
    #[default]
    Alive,
    At(Instant),
    Requested,
    Move(String, String),
}

fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}

impl Combat {
    pub(super) fn set_walk_speed(&mut self, speed: u32) {
        self.walk_speed = (speed > 0).then_some(speed);
    }

    pub(super) fn reset_spawn_point(&mut self) {
        self.spawn = None;
    }

    pub(super) fn call(
        &mut self,
        world: &mut World,
        callback: &str,
        args: &[Value],
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Option<Result<Value, BridgeError>> {
        if !callback.starts_with("combat.") && !callback.starts_with("skua.") {
            return self.movement(world, callback, args, send);
        }
        let first = args.first().unwrap_or(&Value::Null);
        let slot = || {
            usize::try_from(integer(first)?)
                .ok()
                .filter(|&slot| slot < Skill::COUNT)
        };
        let flag = |i| args.get(i) == Some(&Value::Bool(true));
        let now = now();
        let result = match callback {
            "combat.attackMonster" => {
                let target = Self::select(world, first);
                if let Some(id) = target {
                    self.engage(world, id, now);
                }
                Value::Bool(target.is_some())
            }
            "combat.cancelAutoAttack" | "combat.cancelTarget" => {
                self.stop_auto();
                if callback == "combat.cancelTarget" {
                    world.target = None;
                }
                Value::Undefined
            }
            "combat.engageMonster" => {
                let id = MonMapId(integer(args.get(1)?)?);
                let fields = args.get(3..)?;
                if !world.alive()
                    || !world.here(text(first)?)
                    || !world
                        .monster(id)
                        .is_some_and(|m| m.alive() && world.here(&m.cell))
                {
                    // A cb or mtls can kill the target without a ct kill event.
                    // Release the current fight so the caller can select again.
                    object([("interrupted", Value::Bool(true))])
                } else {
                    if flag(2) || world.target != Some(id) {
                        self.engage(world, id, now);
                    }
                    self.snapshot(world, fields, now)
                }
            }
            "combat.getSnapshot" => self.snapshot(world, args, now),
            "combat.useSkill" => {
                let slot = text(first)
                    .and_then(|s| s.parse::<usize>().ok())
                    .or_else(slot);
                let Some(slot) = slot.filter(|&slot| slot < Skill::COUNT) else {
                    return Some(Ok(Value::Bool(false)));
                };
                if let Some(selector) = args.get(1).filter(|v| **v != Value::Null) {
                    let Some(id) = Self::select(world, selector) else {
                        return Some(Ok(Value::Bool(false)));
                    };
                    world.target = Some(id);
                }
                return Some(
                    self.cast(world, slot, flag(2), now, &mut send)
                        .map(|action| Value::Bool(action.is_some())),
                );
            }
            "combat.canUseSkill" | "skua.canUseSkill" => {
                let ready = slot().is_some_and(|index| self.ready(world, index, flag(1), now));
                if callback == "skua.canUseSkill" {
                    Value::String(ready.to_string())
                } else {
                    Value::Bool(ready)
                }
            }
            "combat.getSkillCooldownRemaining" => {
                Value::Number(slot().map_or(0, |slot| self.remaining(world, slot, now)) as f64)
            }
            "combat.getConsumableSkillItem" => {
                let c = &world.character;
                match c.item {
                    Some(id) => object([
                        ("itemId", Value::Number(id.0 as f64)),
                        (
                            "ready",
                            Value::Bool(self.ready(world, Skill::ITEM_SLOT, true, now)),
                        ),
                    ]),
                    None => Value::Null,
                }
            }
            "combat.castConsumableOnMonster" => {
                let Some(id) = Self::select(world, first) else {
                    return Some(Ok(Value::Null));
                };
                let item = integer(args.get(1)?)?;
                if world.character.item.map(|id| id.0) != Some(i64::from(item))
                    || !self.ready(world, Skill::ITEM_SLOT, true, now)
                {
                    return Some(Ok(Value::Null));
                }
                world.target = Some(id);
                return Some(
                    self.cast(world, Skill::ITEM_SLOT, false, now, &mut send)
                        .map(|result| {
                            result.map_or(Value::Null, |action| {
                                object([
                                    ("actionId", Value::Number(f64::from(action))),
                                    ("itemId", Value::Number(f64::from(item))),
                                    ("monsterMapId", Value::Number(id.0 as f64)),
                                ])
                            })
                        }),
                );
            }
            "skua.globalCooldownRemaining" => {
                Value::String(self.global_remaining(world, now).to_string())
            }
            "skua.skillTurn" => {
                let alive = world.alive();
                if alive && (flag(0) || world.target().is_some()) && world.character.initialized {
                    object([
                        ("alive", Value::Bool(true)),
                        ("ready", Value::Bool(true)),
                        (
                            "cooldown",
                            Value::Number(self.global_remaining(world, now) as f64),
                        ),
                        (
                            "rank",
                            Value::Number(f64::from(world.character.rank.unwrap_or(0))),
                        ),
                    ])
                } else {
                    object([("alive", Value::Bool(alive)), ("ready", Value::Bool(false))])
                }
            }
            _ => return self.movement(world, callback, args, send),
        };
        Some(Ok(result))
    }

    fn select(world: &World, selector: &Value) -> Option<MonMapId> {
        if !world.alive() {
            return None;
        }
        world
            .monsters()
            .iter()
            .find(|m| m.alive() && world.here(&m.cell) && matches(m, selector))
            .map(|m| m.id)
    }

    fn engage(&mut self, world: &mut World, id: MonMapId, now: Instant) {
        world.target = Some(id);
        self.auto = true;
        self.schedule_auto(world, now);
    }

    fn stop_auto(&mut self) {
        self.auto = false;
        self.next_auto = None;
    }

    pub(super) fn observe(&mut self, world: &mut World, cmd: &str, body: &Json) {
        let now = now();
        match cmd {
            "moveToArea" => {
                self.reset_spawn_point();
                self.changed_cell();
                self.reply_due = None;
                self.respawn = Respawn::Alive;
            }
            "ct" | "cb" => {
                for key in ["sara", "sarsa"] {
                    if let Some(results) = body[key].as_array() {
                        for result in results {
                            self.settle(world, result, now);
                        }
                    }
                }
            }
            "sar" | "sars" => self.settle(world, body, now),
            "sAct" => self.clocks[Skill::ITEM_SLOT] = Clock::default(),
            "updateClass" if flex::int(&body["uid"]).ok() == world.player_id().map(|id| id.0) => {
                self.stop_auto();
                self.clocks[..Skill::ITEM_SLOT].fill_with(Clock::default);
            }
            "resTimed" => {
                let (cell, pad) = match (body[2].as_str(), body[3].as_str()) {
                    (Some(cell), Some(pad)) if !cell.is_empty() && !pad.is_empty() => {
                        (cell.to_owned(), pad.to_owned())
                    }
                    _ => self
                        .spawn
                        .clone()
                        .unwrap_or_else(|| ("Enter".into(), "Spawn".into())),
                };
                self.respawn = Respawn::Move(cell, pad);
                self.reply_due = Some(now);
            }
            "respawnMon" => {
                for id in respawn_ids(body) {
                    if world
                        .monster(id)
                        .is_some_and(|m| m.aggressive && world.here(&m.cell))
                        && !self.aggro.contains(&id)
                    {
                        self.aggro.push(id);
                        self.reply_due = Some(now);
                    }
                }
            }
            "warning" => self.warning(body[2].as_str().unwrap_or_default(), now),
            "spcs" | "mtls" | "uotls" | "initUserData" | "initUserDatas" | "stu" | "clearAuras"
            | "aura+" | "aura++" | "aura-" | "aura--" | "aura=" => {}
            _ => return,
        }
        if world.dead() {
            self.stop_auto();
            if matches!(self.respawn, Respawn::Alive) {
                self.respawn = Respawn::At(now + RESPAWN_DELAY);
            }
        } else if world.alive() && !matches!(self.respawn, Respawn::Move(..)) {
            self.respawn = Respawn::Alive;
        }
        if self.auto {
            self.schedule_auto(world, now);
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        let respawn = match self.respawn {
            Respawn::At(at) => Some(at),
            _ => None,
        };
        self.clocks
            .iter()
            .filter_map(Clock::expiry)
            .chain(self.reply_due)
            .chain(self.next_auto)
            .chain(respawn)
            .min()
    }

    pub(super) fn tick(
        &mut self,
        world: &mut World,
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Result<(), BridgeError> {
        let now = now();
        self.reply_due = None;
        for (slot, clock) in self.clocks.iter_mut().enumerate() {
            clock.expire(slot, now);
        }
        match std::mem::take(&mut self.respawn) {
            Respawn::At(at) if now >= at => {
                if let (Some(area), Some(id)) = (world.area(), world.player_id())
                    && world.dead()
                {
                    send(encode::res_player_timed(area, id))?;
                }
                self.respawn = Respawn::Requested;
            }
            Respawn::Move(cell, pad) => {
                self.jump(world, &cell, &pad, false, &mut send)?;
                if world.dead() {
                    self.respawn = Respawn::Requested;
                }
            }
            other => self.respawn = other,
        }
        if !self.aggro.is_empty() {
            self.aggro.retain(|id| {
                world
                    .monster(*id)
                    .is_some_and(|m| world.here(&m.cell) && m.alive())
            });
            if let Some(area) = world.area()
                && world.alive()
                && !self.aggro.is_empty()
            {
                send(encode::aggro_mon(area, &self.aggro))?;
            }
            self.aggro.clear();
        }
        if self.auto {
            self.schedule_auto(world, now);
            if self.next_auto.take_if(|at| *at <= now).is_some() {
                self.cast(world, 0, false, now, &mut send)?;
            }
        }
        Ok(())
    }
}
