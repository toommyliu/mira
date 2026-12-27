use crate::ids::{MonMapId, MonsterId};
use serde::{Deserialize, Serialize};

pub fn same_name(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.trim().eq_ignore_ascii_case(b.trim())
    } else {
        name_key(a) == name_key(b)
    }
}

pub fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Dead,
    Idle,
    Combat,
}

impl State {
    pub fn from_game(state: i32) -> Option<Self> {
        match state {
            0 => Some(State::Dead),
            1 => Some(State::Idle),
            2 => Some(State::Combat),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Faction {
    pub faction_id: i32,
    pub name: String,
    pub rank: i32,
    pub rep: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub guild: Option<String>,
    pub level: Option<u32>,
    pub class: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Location {
    pub map: String,
    pub room: Option<u32>,
    pub house: Option<String>,
    pub cell: String,
    pub pad: String,
}

impl Location {
    pub fn same_map(&self, other: &Self) -> bool {
        self.map == other.map && self.room == other.room && self.house == other.house
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AuraValue {
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Aura {
    pub name: String,
    pub value: Option<AuraValue>,
    pub stack: i32,
    pub category: Option<String>,
    pub icon: Option<String>,
    pub persistent: bool,
    pub duration: f64,
    pub expires_at: Option<f64>,
}

impl Aura {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stack(&self) -> i32 {
        self.stack
    }

    pub fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    pub fn number(&self) -> Option<f64> {
        match &self.value {
            Some(AuraValue::Number(number)) => Some(*number),
            Some(AuraValue::Text(text)) => text
                .trim()
                .parse()
                .ok()
                .filter(|number: &f64| number.is_finite()),
            None => None,
        }
    }

    pub fn is_named(&self, name: &str) -> bool {
        same_name(&self.name, name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomPlayer {
    pub name: String,
    pub username: String,
    pub user_id: i32,
    pub position: Option<Position>,
    pub cell: String,
    pub pad: String,
    pub hp: f64,
    pub max_hp: f64,
    pub mp: f64,
    pub max_mp: f64,
    pub level: f64,
    pub state: Option<State>,
    pub afk: bool,
    pub auras: Vec<Aura>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monster {
    pub mon_map_id: MonMapId,
    pub monster_id: MonsterId,
    pub name: String,
    pub race: String,
    pub cell: String,
    pub hp: f64,
    pub max_hp: f64,
    pub level: f64,
    pub state: Option<State>,
    pub auras: Vec<Aura>,
    #[serde(skip)]
    pub available: bool,
    pub aggressive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drop {
    pub item_id: i32,
    pub name: String,
    pub quantity: i32,
    pub rate: Option<f64>,
    pub boosted_rate: Option<f64>,
    pub event_drop: bool,
    pub quest_gated: bool,
    pub required_quest_ids: Vec<i64>,
    #[serde(skip)]
    pub category: String,
    #[serde(skip)]
    pub member: bool,
    #[serde(skip)]
    pub coins: bool,
    #[serde(skip)]
    pub rarity: Option<i32>,
    #[serde(skip)]
    pub max_stack: Option<i32>,
    #[serde(skip)]
    pub varies: bool,
    #[serde(skip)]
    pub gating_quests: Vec<String>,
    #[serde(skip)]
    pub objective_of: Vec<String>,
}
