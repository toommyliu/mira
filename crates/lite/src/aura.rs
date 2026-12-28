use std::time::{Duration, Instant};

use mira_protocol::{EntityId, MonMapId, flex};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

const STALE_GRACE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AuraValue {
    Number(f64),
    Text(String),
}

impl AuraValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            AuraValue::Number(n) => Some(*n),
            AuraValue::Text(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            AuraValue::Text(s) => Some(s),
            AuraValue::Number(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Aura {
    pub name: String,
    pub category: Option<String>,
    pub icon: String,
    pub description: String,
    pub duration: f64,
    pub stacks: u32,
    pub value: Option<AuraValue>,
    pub effects: Vec<StatEffect>,
    pub persistent: bool,
    pub caster: Option<Actor>,
    #[serde(skip)]
    pub applied: Instant,
    #[serde(rename = "remaining_ms", serialize_with = "remaining_ms")]
    pub expires: Option<Instant>,
}

impl Aura {
    pub fn is_live(&self, now: Instant) -> bool {
        self.expires.is_none_or(|expires| expires > now)
    }

    fn is_stale(&self, now: Instant) -> bool {
        self.expires
            .is_some_and(|expires| expires.checked_add(STALE_GRACE).is_some_and(|at| now >= at))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HudAura {
    pub name: String,
    pub stacks: u32,
    pub duration: f64,
    pub icon: String,
    pub description: String,
    pub persistent: bool,
    #[serde(rename = "remaining_ms", serialize_with = "remaining_ms")]
    pub expires: Option<Instant>,
}

fn remaining_ms<S: Serializer>(expires: &Option<Instant>, s: S) -> Result<S::Ok, S::Error> {
    let now = Instant::now();
    expires
        .map(|at| at.saturating_duration_since(now).as_millis() as u64)
        .serialize(s)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatEffect {
    #[serde(rename(deserialize = "sta"), default)]
    pub stat: String,
    #[serde(rename(deserialize = "typ"), default)]
    pub op: String,
    #[serde(rename(deserialize = "val"), default, deserialize_with = "flex::float")]
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Monster(MonMapId),
    Player(EntityId),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Auras {
    pub active: Vec<Aura>,
    pub passive: Vec<Aura>,
}

impl Auras {
    pub fn live(&self, now: Instant) -> impl Iterator<Item = &Aura> {
        self.active.iter().filter(move |aura| aura.is_live(now))
    }

    pub fn hud(&self, now: Instant) -> Vec<HudAura> {
        let mut grouped: Vec<HudAura> = Vec::new();
        for aura in self.live(now) {
            if let Some(existing) = grouped.iter_mut().find(|entry| entry.name == aura.name) {
                existing.stacks = existing.stacks.max(aura.stacks);
                existing.duration = existing.duration.max(aura.duration);
                existing.persistent |= aura.persistent;
                if existing.icon.is_empty() && !aura.icon.is_empty() {
                    existing.icon.clone_from(&aura.icon);
                }
                if existing.description.is_empty() && !aura.description.is_empty() {
                    existing.description.clone_from(&aura.description);
                }
                existing.expires = match (existing.expires, aura.expires) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
            } else {
                grouped.push(HudAura {
                    name: aura.name.clone(),
                    stacks: aura.stacks,
                    duration: aura.duration,
                    icon: aura.icon.clone(),
                    description: aura.description.clone(),
                    persistent: aura.persistent,
                    expires: aura.expires,
                });
            }
        }
        grouped
    }

    pub fn apply(&mut self, change: &AuraChange, now: Instant) -> Vec<AuraDelta> {
        self.active.retain(|aura| !aura.is_stale(now));
        let caster = change.caster.as_deref().and_then(target);
        let mut deltas = Vec::new();
        match change.cmd.as_str() {
            "aura+" | "aura++" => {
                for data in change.entries() {
                    if data.name.is_empty() {
                        continue;
                    }
                    let incoming = data.to_aura(caster, now);
                    if data.is_new {
                        self.active.retain(|held| {
                            held.is_live(now)
                                || held.name != incoming.name
                                || held.caster != incoming.caster
                        });
                        deltas.push(AuraDelta::Added {
                            name: incoming.name.clone(),
                            stacks: incoming.stacks,
                        });
                        self.active.push(incoming);
                        continue;
                    }
                    let explicit_persistent = data.persist || data.kind.as_deref() == Some("p");
                    let mut updated = false;
                    for held in self
                        .active
                        .iter_mut()
                        .filter(|held| held.name == incoming.name && held.caster == incoming.caster)
                    {
                        if let Some(dur) = data.duration {
                            held.duration = dur;
                            held.expires = incoming.expires;
                            if dur <= 0.0 {
                                held.persistent = true;
                            }
                        }
                        if data.stacks.is_some() {
                            held.stacks = incoming.stacks;
                        }
                        if data.value.is_some() {
                            held.value = incoming.value.clone();
                        }
                        if data.category.is_some() {
                            held.category = incoming.category.clone();
                        }
                        if !incoming.icon.is_empty() {
                            held.icon.clone_from(&incoming.icon);
                        }
                        if !incoming.description.is_empty() {
                            held.description.clone_from(&incoming.description);
                        }
                        if !incoming.effects.is_empty() {
                            held.effects.clone_from(&incoming.effects);
                        }
                        held.persistent |= explicit_persistent;
                        updated = true;
                    }
                    if !updated {
                        deltas.push(AuraDelta::Added {
                            name: incoming.name.clone(),
                            stacks: incoming.stacks,
                        });
                        self.active.push(incoming);
                    }
                }
            }
            "aura+p" => {
                self.passive.extend(
                    change
                        .entries()
                        .filter(|data| !data.name.is_empty())
                        .map(|data| data.to_aura(caster, now)),
                );
            }
            "aura=" => {
                for data in change.entries() {
                    if let Some(stacks) = data.stacks {
                        for held in self
                            .active
                            .iter_mut()
                            .filter(|a| a.is_live(now) && a.name == data.name)
                        {
                            held.stacks = stacks.max(1);
                        }
                    }
                }
            }
            "aura-" | "aura--" => {
                for data in change.entries() {
                    if let Some(stacks) = data.stacks.filter(|&stacks| stacks > 0) {
                        for held in self
                            .active
                            .iter_mut()
                            .filter(|a| a.is_live(now) && a.name == data.name)
                        {
                            held.stacks = stacks;
                            if let (Some(duration), Some(_)) = (data.duration, held.expires) {
                                held.expires = expiry(duration, now);
                                held.duration = held.duration.max(duration);
                            }
                        }
                        continue;
                    }
                    remove_first(&mut self.passive, &data.name);
                    if remove_first_live(&mut self.active, &data.name, now) {
                        deltas.push(AuraDelta::Removed {
                            name: data.name.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
        self.active.retain(|aura| !aura.is_stale(now));
        deltas
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.passive.clear();
    }

    pub fn clear_unless_persistent(&mut self) {
        self.active.retain(|aura| aura.persistent);
    }

    pub fn clear_passives(&mut self) {
        self.passive.clear();
    }
}

fn expiry(secs: f64, now: Instant) -> Option<Instant> {
    Some(secs)
        .filter(|secs| *secs > 0.0)
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
        .and_then(|lasts| now.checked_add(lasts))
}

fn remove_first(auras: &mut Vec<Aura>, name: &str) -> bool {
    let at = auras.iter().position(|aura| aura.name == name);
    at.map(|at| auras.remove(at)).is_some()
}

fn remove_first_live(auras: &mut Vec<Aura>, name: &str, now: Instant) -> bool {
    let at = auras
        .iter()
        .position(|aura| aura.name == name && aura.is_live(now))
        .or_else(|| auras.iter().position(|aura| aura.name == name));
    at.map(|at| auras.remove(at)).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuraDelta {
    Added { name: String, stacks: u32 },
    Removed { name: String },
}

pub fn target(info: &str) -> Option<Actor> {
    let (kind, id) = info.trim().split_once(':')?;
    let id = id.trim().parse().ok()?;
    match kind.trim() {
        "m" => Some(Actor::Monster(MonMapId(id))),
        "p" => Some(Actor::Player(EntityId(id))),
        _ => None,
    }
}

pub fn targets(info: &str) -> impl Iterator<Item = Actor> + '_ {
    info.split(',').filter_map(target)
}

#[derive(Deserialize)]
pub struct AuraChange {
    pub cmd: String,
    #[serde(rename = "tInf", default)]
    pub target: Option<String>,
    #[serde(rename = "cInf", default)]
    pub caster: Option<String>,
    #[serde(default)]
    pub auras: Option<Vec<AuraData>>,
    #[serde(default)]
    pub aura: Option<AuraData>,
}

impl AuraChange {
    pub fn entries(&self) -> impl Iterator<Item = &AuraData> {
        self.auras
            .as_deref()
            .into_iter()
            .flatten()
            .chain(self.auras.is_none().then_some(self.aura.as_ref()).flatten())
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries().map(|a| a.name.as_str())
    }

    pub fn removes(&self) -> bool {
        matches!(self.cmd.as_str(), "aura-" | "aura--")
    }

    pub fn is_final_removal(&self, name: &str) -> bool {
        self.removes()
            && self
                .entries()
                .any(|a| a.name.eq_ignore_ascii_case(name) && a.stacks.unwrap_or(0) == 0)
    }

    pub fn target_actors(&self) -> impl Iterator<Item = Actor> + '_ {
        self.target.as_deref().into_iter().flat_map(targets)
    }
}

#[derive(Deserialize)]
pub struct AuraData {
    #[serde(rename = "nam", default)]
    pub name: String,
    #[serde(rename = "cat", default)]
    pub category: Option<String>,
    #[serde(default)]
    pub icon: String,
    #[serde(rename = "desc", default)]
    pub description: String,
    #[serde(rename = "dur", default, deserialize_with = "flex::opt_float")]
    pub duration: Option<f64>,
    #[serde(rename = "stk", default, deserialize_with = "flex::opt_int")]
    pub stacks: Option<u32>,
    #[serde(rename = "val", default, deserialize_with = "aura_value")]
    pub value: Option<AuraValue>,
    #[serde(rename = "e", default)]
    pub effects: Vec<StatEffect>,
    #[serde(rename = "isNew", default, deserialize_with = "flex::bool")]
    pub is_new: bool,
    #[serde(rename = "t", default)]
    pub kind: Option<String>,
    #[serde(rename = "persist", default, deserialize_with = "flex::bool")]
    pub persist: bool,
}

impl AuraData {
    fn to_aura(&self, caster: Option<Actor>, now: Instant) -> Aura {
        let duration = self.duration.unwrap_or(0.0);
        let persistent = self.persist || self.kind.as_deref() == Some("p") || duration <= 0.0;
        Aura {
            name: self.name.clone(),
            category: self.category.clone(),
            icon: self.icon.clone(),
            description: self.description.clone(),
            duration,
            stacks: self.stacks.unwrap_or(1).max(1),
            value: self.value.clone(),
            effects: self.effects.clone(),
            persistent,
            caster,
            applied: now,
            expires: expiry(duration, now),
        }
    }
}

fn aura_value<'de, D: Deserializer<'de>>(d: D) -> Result<Option<AuraValue>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Null => None,
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()).map(AuraValue::Number),
        Value::String(s) => match s.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => Some(AuraValue::Number(n)),
            _ if !s.is_empty() => Some(AuraValue::Text(s)),
            _ => None,
        },
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(json: serde_json::Value) -> AuraChange {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn refresh_moves_expiry_and_preserves_metadata() {
        let t0 = Instant::now();
        let mut auras = Auras::default();
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Burn", "dur": 6, "icon": "burn", "desc": "Burn description", "isNew": true}]})),
            t0,
        );
        assert_eq!(auras.active[0].expires, Some(t0 + Duration::from_secs(6)));
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Burn", "dur": 10}]})),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(auras.active[0].expires, Some(t0 + Duration::from_secs(11)));
        assert_eq!(auras.active[0].applied, t0);
        assert_eq!(auras.active[0].icon, "burn");
        assert_eq!(auras.active[0].description, "Burn description");
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Burn", "dur": 1e300}]})),
            t0,
        );
        assert_eq!(auras.active[0].expires, None);
    }

    #[test]
    fn partial_removal_and_hud_projection_stay_consistent() {
        let t0 = Instant::now();
        let mut auras = Auras::default();
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "p:1",
                "auras": [{"nam": "Feeding", "dur": 10, "t": "s", "stk": 5, "isNew": true},
                          {"nam": "Doom", "dur": 0, "isNew": true}]})),
            t0,
        );
        auras.apply(
            &change(serde_json::json!({"cmd": "aura=", "auras": [{"nam": "Doom", "stk": 9}]})),
            t0,
        );
        let stacks = |auras: &Auras, at: Instant| -> Vec<(String, u32)> {
            auras
                .hud(at)
                .into_iter()
                .map(|hud| (hud.name, hud.stacks))
                .collect()
        };
        assert_eq!(
            stacks(&auras, t0),
            [("Feeding".into(), 5), ("Doom".into(), 9)]
        );

        let deltas = auras.apply(
            &change(
                serde_json::json!({"cmd": "aura-", "aura": {"nam": "Feeding", "stk": 3, "dur": 4}}),
            ),
            t0 + Duration::from_secs(1),
        );
        assert!(deltas.is_empty());
        assert_eq!(
            stacks(&auras, t0 + Duration::from_secs(1)),
            [("Feeding".into(), 3), ("Doom".into(), 9)]
        );
        assert_eq!(auras.active[0].expires, Some(t0 + Duration::from_secs(5)));

        let deltas = auras.apply(
            &change(serde_json::json!({"cmd": "aura-", "aura": {"nam": "Feeding"}})),
            t0 + Duration::from_secs(2),
        );
        assert_eq!(
            deltas,
            [AuraDelta::Removed {
                name: "Feeding".into()
            }]
        );
        assert_eq!(
            stacks(&auras, t0 + Duration::from_secs(2)),
            [("Doom".into(), 9)]
        );
    }

    #[test]
    fn late_refresh_and_multi_target_packets_work_from_single_store() {
        let t0 = Instant::now();
        let mut auras = Auras::default();
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "cat": "stun", "dur": 2, "isNew": true}]})),
            t0,
        );
        assert!(auras.hud(t0 + Duration::from_secs(3)).is_empty());

        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "dur": 4}]})),
            t0 + Duration::from_secs(3),
        );
        assert_eq!(auras.hud(t0 + Duration::from_secs(3)).len(), 1);
        assert_eq!(auras.active[0].category.as_deref(), Some("stun"));
        assert_eq!(auras.active[0].expires, Some(t0 + Duration::from_secs(7)));
        assert!(!auras.active[0].persistent);

        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "stk": 2}]})),
            t0 + Duration::from_secs(4),
        );
        assert!(!auras.active[0].persistent);
        auras.clear_unless_persistent();
        assert!(auras.active.is_empty());

        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "cat": "stun", "dur": 2, "isNew": true}]})),
            t0,
        );
        let deltas = auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "dur": 5}]})),
            t0 + Duration::from_secs(20),
        );
        assert_eq!(
            deltas,
            [AuraDelta::Added {
                name: "Stun".into(),
                stacks: 1,
            }]
        );
        assert_eq!(auras.active[0].applied, t0 + Duration::from_secs(20));

        let multi = change(serde_json::json!({
            "cmd": "aura+", "tInf": "p:1,p:2", "cInf": "m:3",
            "auras": [{"nam": "Skill Locked", "val": "Strike", "dur": 5}]
        }));
        let actors: Vec<_> = multi.target_actors().collect();
        assert_eq!(
            actors,
            [Actor::Player(EntityId(1)), Actor::Player(EntityId(2))]
        );
        let mut locked = Auras::default();
        locked.apply(&multi, t0);
        assert_eq!(
            locked.active[0].value,
            Some(AuraValue::Text("Strike".into()))
        );
    }

    #[test]
    fn removal_prefers_live_aura_over_expired_grace_entry() {
        let t0 = Instant::now();
        let mut auras = Auras::default();
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:1",
                "auras": [{"nam": "Stun", "cat": "stun", "dur": 2, "isNew": true}]})),
            t0,
        );
        // Different caster applies a new live Stun while m:1's Stun is expired inside grace.
        auras.apply(
            &change(serde_json::json!({"cmd": "aura+", "cInf": "m:2",
                "auras": [{"nam": "Stun", "cat": "stun", "dur": 5, "isNew": true}]})),
            t0 + Duration::from_secs(3),
        );
        auras.apply(
            &change(serde_json::json!({"cmd": "aura-", "aura": {"nam": "Stun"}})),
            t0 + Duration::from_secs(4),
        );
        assert!(auras.hud(t0 + Duration::from_secs(4)).is_empty());
        assert_eq!(auras.live(t0 + Duration::from_secs(4)).count(), 0);
    }
}
