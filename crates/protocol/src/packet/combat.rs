use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{Format, Packet};
use crate::{MonMapId, fields, model::combat::Vitals};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetType {
    Monster,
    Player,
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

#[derive(Deserialize)]
pub struct AuraChange {
    #[serde(default, deserialize_with = "fields::text")]
    pub cmd: String,
    #[serde(rename = "tInf", default, deserialize_with = "fields::text")]
    pub targets: String,
    #[serde(default)]
    pub auras: Vec<AuraEntry>,
    pub aura: Option<AuraEntry>,
}

#[derive(Deserialize)]
pub struct AuraEntry {
    #[serde(rename = "nam", default, deserialize_with = "fields::text")]
    pub name: String,
    #[serde(rename = "dur", default, deserialize_with = "fields::number")]
    pub duration: Option<f64>,
    #[serde(rename = "stk", default, deserialize_with = "fields::number")]
    pub stack: Option<f64>,
    #[serde(default, deserialize_with = "fields::present")]
    pub icon: Option<String>,
}

#[derive(Deserialize)]
pub struct CtPacket {
    #[serde(rename = "m", default, deserialize_with = "section")]
    pub monsters: HashMap<String, MonsterState>,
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

#[derive(Deserialize)]
pub struct CbPacket {
    #[serde(rename = "m", default, deserialize_with = "section")]
    pub monsters: HashMap<String, MonsterState>,
    #[serde(rename = "p", default, deserialize_with = "section")]
    pub players: HashMap<String, Option<Vitals>>,
}

impl Packet for CbPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "cb";
}

#[derive(Deserialize)]
pub struct MonsterState {
    #[serde(rename = "intState", default, deserialize_with = "fields::integer")]
    pub state: Option<i32>,
    #[serde(rename = "intHP", default, deserialize_with = "fields::integer")]
    pub hp: Option<i32>,
}

impl MonsterState {
    pub fn may_revive(&self) -> bool {
        self.state != Some(0) && self.hp.or(self.state).is_some_and(|value| value > 0)
    }
}

impl Packet for CtPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "ct";
}

fn section<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    input: D,
) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum CombatSection<T> {
        Valid(T),
        Invalid(serde::de::IgnoredAny),
    }

    Ok(match CombatSection::deserialize(input)? {
        CombatSection::Valid(section) => section,
        CombatSection::Invalid(_) => T::default(),
    })
}

#[derive(Deserialize)]
pub struct Animation {
    #[serde(default, deserialize_with = "message")]
    pub msg: String,
    #[serde(rename = "cInf", default, deserialize_with = "fields::text")]
    pub caster: String,
    #[serde(rename = "tInf", default, deserialize_with = "fields::text")]
    pub target: String,
}

fn message<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(text) => text,
        serde_json::Value::Array(lines) => lines
            .iter()
            .map(|line| line.as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    })
}

#[derive(Deserialize)]
pub struct UserMessagePacket {
    #[serde(rename = "s", default, deserialize_with = "fields::text")]
    pub text: String,
}

impl Packet for UserMessagePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "umsg";
}

impl CtPacket {
    pub fn deaths(&self) -> Vec<MonMapId> {
        let mut deaths: Vec<_> = self
            .monsters
            .iter()
            .filter(|(_, monster)| monster.state == Some(0))
            .filter_map(|(id, _)| id.parse().ok().map(MonMapId))
            .collect();
        deaths.sort_unstable();
        deaths
    }
}

#[derive(Deserialize)]
pub struct Acknowledged {
    #[serde(rename = "actionResult", default)]
    pub result: Option<ActionResult>,
    #[serde(rename = "actID", default, deserialize_with = "fields::integer")]
    action: Option<i64>,
    #[serde(rename = "iRes", default, deserialize_with = "fields::integer")]
    outcome: Option<i64>,
}

#[derive(Deserialize)]
pub struct ActionResult {
    #[serde(rename = "actID", default, deserialize_with = "fields::integer")]
    action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "fields::text")]
    pub caster: String,
    #[serde(rename = "ct", default, deserialize_with = "fields::number")]
    pub milliseconds: Option<f64>,
}

#[derive(Deserialize)]
pub struct Applied {
    #[serde(rename = "actID", default, deserialize_with = "fields::integer")]
    action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "fields::text")]
    caster: String,
    #[serde(rename = "iRes", default, deserialize_with = "fields::integer")]
    outcome: Option<i64>,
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

fn caster(reference: &str) -> Option<i32> {
    let reference = reference.rsplit('>').next()?;
    match targets(reference).next()? {
        (TargetType::Player, id) => Some(id),
        (TargetType::Monster, _) => None,
    }
}
