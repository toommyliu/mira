use std::time::{Duration, Instant};

use serde_json::Value;

use super::{World, int, rows};
use crate::{
    EntityId, MonMapId, flex,
    packet::combat::{TargetType, targets},
};

#[derive(Debug, Default)]
pub struct Auras {
    pub hud: Vec<HudAura>,
    pub applied: Vec<AppliedAura>,
    pub passive: Vec<AppliedAura>,
}

#[derive(Debug)]
pub struct HudAura {
    pub seq: u64,
    pub name: String,
    pub icon: String,
    pub description: String,
    pub stacks: i32,
    pub persistent: bool,
    pub duration: f64,
    pub expires: Option<Instant>,
}

#[derive(Debug)]
pub struct AppliedAura {
    pub name: String,
    pub value: Value,
    pub icon: String,
    pub timing: String,
    pub duration: f64,
    pub category: String,
    disables: bool,
    pub persistent: bool,
    pub applied_at: Instant,
    pub ended: bool,
    pub caster: String,
    pub expires: Option<Instant>,
}

fn seconds(value: &Value) -> f64 {
    flex::float(value)
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .unwrap_or(0.0)
}

fn expires(now: Instant, seconds: f64) -> Option<Instant> {
    if seconds <= 0.0 {
        return None;
    }
    now.checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

impl World {
    pub(super) fn aura(&mut self, cmd: &str, packet: &Value, now: Instant) {
        let Some(references) = packet["tInf"].as_str() else {
            return;
        };
        let caster = packet["cInf"].as_str().unwrap_or_default();
        let updates = packet["auras"]
            .as_array()
            .map_or_else(|| std::slice::from_ref(&packet["aura"]), Vec::as_slice);
        for (kind, id) in targets(references) {
            let auras = match kind {
                TargetType::Monster => {
                    let Some(&at) = self.by_id.get(&MonMapId(id)) else {
                        continue;
                    };
                    let monster = &mut self.monsters[at];
                    if monster.vitals.dead() {
                        continue;
                    }
                    &mut monster.auras
                }
                TargetType::Player => {
                    let Some(player) = self
                        .me
                        .iter_mut()
                        .chain(&mut self.others)
                        .find(|p| p.id == EntityId(id.into()))
                    else {
                        continue;
                    };
                    &mut player.auras
                }
            };
            for change in updates {
                auras.apply(cmd, caster, change, now, &mut self.aura_seq);
            }
        }
    }
}

impl Auras {
    pub fn visible(&self, now: Instant) -> impl Iterator<Item = &HudAura> {
        self.hud.iter().filter(move |a| {
            a.expires
                .is_none_or(|end| now.saturating_duration_since(end) <= Duration::from_secs(10))
        })
    }

    pub fn disabled(&self, now: Instant) -> bool {
        self.applied
            .iter()
            .any(|a| a.disables() && a.expires.is_none_or(|end| end > now))
    }

    pub(super) fn clear_temporary(&mut self) {
        self.applied.retain(|a| a.persistent);
        self.hud.retain(|a| a.persistent);
    }

    pub(super) fn seed(&mut self, seed: &Value, now: Instant, seq: &mut u64) {
        self.hud.clear();
        for row in rows(seed) {
            let Some(name) = row[0].as_str().filter(|_| rows(row).len() >= 5) else {
                continue;
            };
            let remaining = seconds(&row[2]);
            *seq += 1;
            self.hud.push(HudAura {
                seq: *seq,
                name: name.into(),
                icon: row[1].as_str().unwrap_or_default().into(),
                description: String::new(),
                stacks: int::<i32>(&row[3]).unwrap_or(1).max(1),
                persistent: flex::bool(&row[4]).unwrap_or(false),
                duration: if remaining > 0.0 {
                    remaining.max(seconds(&row[5]))
                } else {
                    0.0
                },
                expires: expires(now, remaining),
            });
        }
    }

    fn apply(&mut self, cmd: &str, caster: &str, data: &Value, now: Instant, seq: &mut u64) {
        let Some(name) = data["nam"].as_str().filter(|name| !name.is_empty()) else {
            return;
        };
        let at = self.hud.iter().position(|a| a.name == name);
        let stacks = int::<i32>(&data["stk"]);
        match cmd {
            "aura=" => {
                if let (Some(i), Some(n)) = (at, stacks) {
                    self.hud[i].stacks = n.max(1);
                }
            }
            "aura-" | "aura--" => {
                if let Some(i) = at {
                    if let Some(n) = stacks.filter(|&n| n > 0) {
                        let aura = &mut self.hud[i];
                        aura.stacks = n;
                        if !data["dur"].is_null() && aura.expires.is_some() {
                            let duration = seconds(&data["dur"]);
                            aura.expires = expires(now, duration);
                            aura.duration = aura.duration.max(duration);
                        }
                    } else {
                        self.hud.remove(i);
                    }
                }
                // World.removeAura clears the effect even when the HUD keeps a stack count.
                for list in [&mut self.applied, &mut self.passive] {
                    if let Some(i) = list.iter().position(|a| a.name == name) {
                        list.remove(i);
                    }
                }
            }
            "aura+" | "aura++" | "aura+p" => {
                let duration = seconds(&data["dur"]);
                let end = expires(now, duration);
                let new = flex::bool(&data["isNew"]).unwrap_or(false);
                let persistent = flex::bool(&data["persist"]).unwrap_or(false);
                if new || cmd == "aura+p" {
                    let list = if cmd == "aura+p" {
                        &mut self.passive
                    } else {
                        &mut self.applied
                    };
                    let category = data["cat"].as_str().unwrap_or_default();
                    list.push(AppliedAura {
                        name: name.into(),
                        value: data["val"].clone(),
                        icon: data["icon"].as_str().unwrap_or_default().into(),
                        timing: data["t"].as_str().unwrap_or_default().into(),
                        duration,
                        category: category.into(),
                        disables: disables(category),
                        applied_at: now,
                        ended: int::<i32>(&data["e"]) == Some(1),
                        persistent,
                        caster: caster.into(),
                        expires: end,
                    });
                } else {
                    for a in self
                        .applied
                        .iter_mut()
                        .filter(|a| a.name == name && a.caster == caster)
                    {
                        a.value = data["val"].clone();
                        a.duration = duration;
                        a.expires = end;
                        a.applied_at = now;
                    }
                }
                if cmd == "aura+p" {
                    return;
                }
                let index = at.unwrap_or_else(|| {
                    *seq += 1;
                    self.hud.push(HudAura {
                        seq: *seq,
                        name: name.into(),
                        icon: String::new(),
                        description: String::new(),
                        stacks: 1,
                        persistent: false,
                        duration: 0.0,
                        expires: None,
                    });
                    self.hud.len() - 1
                });
                let aura = &mut self.hud[index];
                if let Some(icon) = data["icon"].as_str() {
                    icon.clone_into(&mut aura.icon);
                }
                if let Some(description) = data["desc"].as_str() {
                    description.clone_into(&mut aura.description);
                }
                aura.stacks = stacks.unwrap_or(1);
                aura.persistent = persistent;
                if data["t"] == "s" && duration > 0.0 {
                    aura.duration = if new {
                        duration
                    } else {
                        aura.duration.max(duration)
                    };
                    aura.expires = end;
                } else {
                    aura.duration = 0.0;
                    aura.expires = None;
                }
            }
            _ => {}
        }
    }
}

impl AppliedAura {
    pub fn disables(&self) -> bool {
        self.disables
    }

    pub fn locks(&self, name: &str) -> bool {
        self.name == "Skill Locked" && self.value == name
    }
}

fn disables(category: &str) -> bool {
    if category.is_empty() {
        return false;
    }
    let normalized = category
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase());
    ["stun", "stone", "paralyze", "disable", "disabled"]
        .iter()
        .any(|name| normalized.clone().eq(name.chars()))
}
