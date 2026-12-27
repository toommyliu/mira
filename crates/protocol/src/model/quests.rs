use super::inventory::ItemCount;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cadence {
    None,
    Daily,
    Weekly,
    Monthly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RewardKind {
    Guaranteed,
    Choice,
    Roll,
    Random,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestStatus {
    Available,
    InProgress,
    Done,
    WaitingForReset,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub completed: bool,
    pub on_cooldown: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestReward {
    #[serde(flatten)]
    pub item: ItemCount,
    pub max_stack: i32,
    pub kind: RewardKind,
    pub drop_chance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quest {
    pub id: i32,
    pub name: String,
    pub status: QuestStatus,
    pub cadence: Cadence,
    pub once: bool,
    pub slot: Option<i32>,
    pub value: Option<i32>,
    pub requirements: Vec<ItemCount>,
    pub rewards: Vec<QuestReward>,
}
