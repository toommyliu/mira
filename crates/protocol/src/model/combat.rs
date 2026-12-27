use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::world::{Aura, Monster, RoomPlayer, State};
use crate::fields;

pub const DEFAULT_ROTATION: [Skill; 4] = [Skill(1), Skill(2), Skill(3), Skill(4)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Skill(u8);

impl Skill {
    pub const ITEM_SLOT: usize = 5;
    pub const COUNT: usize = Self::ITEM_SLOT + 1;

    pub fn index(self) -> i32 {
        i32::from(self.0)
    }

    pub fn consumable(self) -> bool {
        usize::from(self.0) == Self::ITEM_SLOT
    }
}

impl From<Skill> for u8 {
    fn from(skill: Skill) -> Self {
        skill.0
    }
}

impl TryFrom<u8> for Skill {
    type Error = String;

    fn try_from(slot: u8) -> Result<Self, Self::Error> {
        if usize::from(slot) <= Self::ITEM_SLOT {
            Ok(Skill(slot))
        } else {
            Err(format!("skill {slot} is not a slot from 0 to 5"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CombatTarget {
    Monster(Monster),
    Player(RoomPlayer),
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Vitals {
    #[serde(rename = "intHP", default, deserialize_with = "fields::integer")]
    pub hp: Option<i32>,
    #[serde(rename = "intHPMax", default, deserialize_with = "fields::integer")]
    pub max_hp: Option<i32>,
    #[serde(rename = "intMP", default, deserialize_with = "fields::integer")]
    pub mp: Option<i32>,
    #[serde(rename = "intMPMax", default, deserialize_with = "fields::integer")]
    pub max_mp: Option<i32>,
    #[serde(rename = "intState", default, deserialize_with = "fields::integer")]
    pub state: Option<i32>,
}

impl Vitals {
    pub fn alive(&self) -> bool {
        self.hp.is_some_and(|hp| hp > 0) && self.state != Some(0)
    }

    pub fn dead(&self) -> bool {
        self.state == Some(0) || self.hp.is_some_and(|hp| hp <= 0)
    }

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

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ResourceLevels {
    pub hp: f64,
    pub max_hp: f64,
    pub mp: f64,
    pub max_mp: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkillState {
    pub cooldown: Duration,
    pub castable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CombatSnapshot {
    pub me: ResourceLevels,
    pub auras: Vec<Aura>,
    pub target_auras: Vec<Aura>,
    pub allies: Vec<ResourceLevels>,
    pub skills: [Option<SkillState>; Skill::COUNT],
}

impl CombatSnapshot {
    pub fn skill(&self, skill: Skill) -> Option<SkillState> {
        self.skills[usize::from(u8::from(skill))]
    }

    pub fn ready(&self, skill: Skill) -> bool {
        self.skill(skill)
            .is_some_and(|state| state.castable && state.cooldown.is_zero())
    }
}
