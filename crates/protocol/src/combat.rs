use crate::{MonMapId, State, TargetType, flex};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Vitals {
    #[serde(rename = "intState", default, deserialize_with = "flex::integer")]
    pub state: Option<i32>,
    #[serde(rename = "intHP", default, deserialize_with = "flex::integer")]
    pub hp: Option<i32>,
    #[serde(rename = "intMP", default, deserialize_with = "flex::integer")]
    pub mp: Option<i32>,
    #[serde(rename = "intHPMax", default, deserialize_with = "flex::integer")]
    pub max_hp: Option<i32>,
    #[serde(rename = "intMPMax", default, deserialize_with = "flex::integer")]
    pub max_mp: Option<i32>,
}

impl Vitals {
    pub fn state(self) -> Option<State> {
        self.state.and_then(State::from_game)
    }

    pub fn combat_state(self) -> Option<State> {
        if self.hp.is_some_and(|hp| hp <= 0) {
            Some(State::Dead)
        } else {
            self.state()
        }
    }

    pub fn may_revive(self) -> bool {
        self.hp.is_some_and(|hp| hp > 0)
            || matches!(self.state(), Some(State::Idle | State::Combat))
    }

    pub fn recovery(self) -> bool {
        self.hp.is_some() || self.mp.is_some()
    }
}

#[derive(Debug, Deserialize)]
pub struct AuraChange {
    #[serde(default, deserialize_with = "flex::text")]
    pub cmd: String,
    #[serde(rename = "tInf", default, deserialize_with = "flex::text")]
    pub targets: String,
    #[serde(default)]
    pub auras: Vec<AuraEntry>,
    pub aura: Option<AuraEntry>,
}

#[derive(Debug, Deserialize)]
pub struct AuraEntry {
    #[serde(rename = "val", default, deserialize_with = "flex::aura_value")]
    pub value: Option<crate::AuraValue>,
    #[serde(rename = "cat", default, deserialize_with = "flex::present")]
    pub category: Option<String>,
    #[serde(rename = "persist", default, deserialize_with = "flex::flag")]
    pub persistent: bool,
    #[serde(rename = "t", default, deserialize_with = "flex::text")]
    pub timing: String,
    #[serde(rename = "nam", default, deserialize_with = "flex::text")]
    pub name: String,
    #[serde(rename = "dur", default, deserialize_with = "flex::number")]
    pub duration: Option<f64>,
    #[serde(rename = "stk", default, deserialize_with = "flex::number")]
    pub stack: Option<f64>,
    #[serde(default, deserialize_with = "flex::present")]
    pub icon: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CtPacket {
    #[serde(rename = "m", default, deserialize_with = "section")]
    pub monsters: HashMap<String, Vitals>,
    #[serde(default, deserialize_with = "section")]
    pub anims: Vec<Option<Animation>>,
    #[serde(rename = "a", default, deserialize_with = "section")]
    pub changes: Vec<Option<AuraChange>>,
    #[serde(rename = "p", default, deserialize_with = "section")]
    pub players: HashMap<String, Option<Vitals>>,
    #[serde(default, deserialize_with = "section")]
    pub sara: Vec<Option<Acknowledged>>,
    #[serde(default, deserialize_with = "section")]
    pub sarsa: Vec<Option<Applied>>,
}

#[derive(Debug, Deserialize)]
pub struct CbPacket {
    #[serde(rename = "a", default, deserialize_with = "section")]
    pub changes: Vec<Option<AuraChange>>,
    #[serde(rename = "m", default, deserialize_with = "section")]
    pub monsters: HashMap<String, Vitals>,
    #[serde(rename = "p", default, deserialize_with = "section")]
    pub players: HashMap<String, Option<Vitals>>,
}

#[derive(Debug, Deserialize)]
pub struct Animation {
    #[serde(default, deserialize_with = "message")]
    pub msg: String,
    #[serde(rename = "cInf", default, deserialize_with = "flex::text")]
    pub caster: String,
    #[serde(rename = "tInf", default, deserialize_with = "flex::text")]
    pub target: String,
}

impl CtPacket {
    fn dead_monsters(&self) -> impl Iterator<Item = MonMapId> {
        self.monsters
            .iter()
            .filter(|(_, monster)| monster.combat_state() == Some(State::Dead))
            .filter_map(|(id, _)| id.parse().ok().map(MonMapId))
    }

    pub fn deaths(&self) -> Vec<MonMapId> {
        let mut deaths: Vec<_> = self.dead_monsters().collect();
        deaths.sort_unstable();
        deaths
    }

    pub fn killed(&self, id: MonMapId) -> bool {
        self.dead_monsters().any(|dead| dead == id)
    }
}

#[derive(Debug, Deserialize)]
pub struct Acknowledged {
    #[serde(rename = "actionResult", default)]
    pub result: Option<ActionResult>,
    #[serde(rename = "actID", default, deserialize_with = "flex::integer")]
    pub action: Option<i64>,
    #[serde(rename = "iRes", default, deserialize_with = "flex::integer")]
    pub outcome: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ActionResult {
    #[serde(rename = "actID", default, deserialize_with = "flex::integer")]
    pub action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "flex::text")]
    pub caster: String,
    #[serde(rename = "ct", default, deserialize_with = "flex::number")]
    pub milliseconds: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct Applied {
    #[serde(rename = "actID", default, deserialize_with = "flex::integer")]
    pub action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "flex::text")]
    pub caster: String,
    #[serde(rename = "iRes", default, deserialize_with = "flex::integer")]
    pub outcome: Option<i64>,
}

impl CtPacket {
    pub fn landed(&self, action: i64, me: i32) -> Option<bool> {
        let single = self.sara.iter().flatten().find_map(|entry| {
            let result = entry.result.as_ref()?;
            let landed = outcome(entry.outcome)?;
            let id = if landed { result.action } else { entry.action };
            (id == Some(action) && caster(&result.caster) == Some(me)).then_some(landed)
        });
        single.or_else(|| {
            self.sarsa.iter().flatten().find_map(|entry| {
                (entry.action == Some(action) && caster(&entry.caster) == Some(me))
                    .then(|| outcome(entry.outcome))
                    .flatten()
            })
        })
    }
}

fn outcome(code: Option<i64>) -> Option<bool> {
    match code? {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

pub(crate) fn caster(reference: &str) -> Option<i32> {
    let reference = reference.rsplit('>').next()?;
    match targets(reference).next()? {
        (TargetType::Player, id) => Some(id),
        (TargetType::Monster, _) => None,
    }
}

impl CtPacket {
    pub fn auras(&self, added: bool) -> impl Iterator<Item = (TargetType, i32, &AuraEntry)> {
        self.changes
            .iter()
            .flatten()
            .filter(move |change| match change.cmd.as_str() {
                "aura+" | "aura++" => added,
                "aura-" | "aura--" => !added,
                _ => false,
            })
            .flat_map(move |change| {
                targets(&change.targets).flat_map(move |(kind, id)| {
                    change
                        .auras
                        .iter()
                        .chain(&change.aura)
                        .filter(move |aura| added || !aura.stack.is_some_and(|stack| stack > 0.0))
                        .map(move |aura| (kind, id, aura))
                })
            })
    }

    pub fn messages(&self) -> impl Iterator<Item = (&str, Option<MonMapId>)> {
        self.anims
            .iter()
            .flatten()
            .filter(|anim| !anim.msg.is_empty())
            .map(|anim| {
                let mon_map_id = targets(&anim.caster)
                    .chain(targets(&anim.target))
                    .find(|(target_type, _)| *target_type == TargetType::Monster)
                    .map(|(_, id)| MonMapId(id));
                (anim.msg.as_str(), mon_map_id)
            })
    }
}

pub fn targets(references: &str) -> impl Iterator<Item = (TargetType, i32)> + '_ {
    references.split(',').filter_map(|reference| {
        let (kind, id) = reference.trim().split_once(':')?;
        let kind = match kind {
            "m" => TargetType::Monster,
            "p" => TargetType::Player,
            _ => return None,
        };
        Some((kind, id.parse().ok()?))
    })
}

// Each section stands on its own. A malformed animation must not hide a death.
fn section<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    input: D,
) -> Result<T, D::Error> {
    let value = <&serde_json::value::RawValue>::deserialize(input)?;
    Ok(serde_json::from_str(value.get()).unwrap_or_default())
}

fn message<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let value = <&serde_json::value::RawValue>::deserialize(input)?.get();
    if value.starts_with('[') {
        #[derive(Deserialize)]
        struct Line(#[serde(deserialize_with = "flex::text")] String);
        let lines: Vec<Line> = serde_json::from_str(value).unwrap_or_default();
        let mut msg = String::new();
        for (index, line) in lines.into_iter().enumerate() {
            if index != 0 {
                msg.push(',');
            }
            msg.push_str(&line.0);
        }
        return Ok(msg);
    }
    Ok(serde_json::from_str(value).unwrap_or_default())
}
