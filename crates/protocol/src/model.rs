use crate::flex;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Name(String);

impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn key(&self) -> String {
        name_key(&self.0)
    }

    pub fn matches(&self, name: &str) -> bool {
        same_name(&self.0, name)
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Self {
        Self(name.trim().to_owned())
    }
}

impl From<String> for Name {
    fn from(name: String) -> Self {
        name.as_str().into()
    }
}

impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Boost {
    Gold,
    Xp,
    Rep,
    ClassPoints,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Faction {
    pub faction_id: i32,
    pub name: String,
    pub rank: i32,
    pub rep: i32,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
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
#[serde(untagged)]
pub enum AuraValue {
    Number(f64),
    Text(String),
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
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

#[derive(
    Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MonMapId(pub i32);

impl fmt::Display for MonMapId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl MonMapId {
    pub fn from_number(number: f64) -> Option<Self> {
        flex::whole(number).map(Self)
    }

    pub fn deserialize_query<'de, D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Self::from_number(f64::deserialize(input)?)
            .ok_or_else(|| serde::de::Error::custom("invalid monster map ID"))
    }
}

#[derive(
    Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct MonsterId(pub i32);

impl fmt::Display for MonsterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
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

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Weapon,
    Class,
    Helm,
    Cape,
}

impl Slot {
    pub const EQUIPMENT: [(&'static str, Self); 4] = [
        ("Weapon", Self::Weapon),
        ("ar", Self::Class),
        ("he", Self::Helm),
        ("ba", Self::Cape),
    ];

    pub fn of(equipment_slot: &str) -> Option<Self> {
        Self::EQUIPMENT
            .into_iter()
            .find_map(|(key, slot)| (key == equipment_slot).then_some(slot))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnhancementKind {
    pub pattern_id: i32,
    pub proc_id: i32,
}

impl EnhancementKind {
    pub const fn pattern(pattern_id: i32) -> Self {
        EnhancementKind {
            pattern_id,
            proc_id: 0,
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemPool {
    #[default]
    Bag,
    Misc,
    Class,
    House,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub item_id: i32,
    pub char_item_id: Option<i64>,
    pub name: String,
    pub description: String,
    pub quantity: i32,
    pub max_stack: i32,
    pub category: String,
    pub slot: String,
    pub link: String,
    pub meta: String,
    pub boosts: Vec<GearBoost>,
    pub file: String,
    pub equipped: bool,
    pub wearable: bool,
    pub worn: bool,
    pub member: bool,
    pub coins: bool,
    pub pool: ItemPool,
    pub class_rank: Option<i32>,
    pub class_points: Option<i32>,
    pub enhancement: Option<Enhancement>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Enhancement {
    pub id: i32,
    pub level: i32,
    pub pattern_id: Option<i32>,
    pub proc_id: Option<i32>,
    pub dps: Option<i32>,
    pub range: Option<i32>,
    pub rarity: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GearBoost {
    #[serde(flatten)]
    pub effect: GearEffect,
    pub percent: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GearEffect {
    Damage { against: DamageTarget },
    Gold,
    Xp,
    Rep,
    ClassPoints,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DamageTarget {
    All,
    Undead,
    Human,
    Chaos,
    Dragonkin,
    Orc,
    Drakath,
    Elemental,
}

impl DamageTarget {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "all" => DamageTarget::All,
            "undead" => DamageTarget::Undead,
            "human" => DamageTarget::Human,
            "chaos" => DamageTarget::Chaos,
            "dragonkin" => DamageTarget::Dragonkin,
            "orc" => DamageTarget::Orc,
            "drakath" => DamageTarget::Drakath,
            "elemental" => DamageTarget::Elemental,
            _ => return None,
        })
    }
}

impl Item {
    pub fn item_id(&self) -> i32 {
        self.item_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn slot(&self) -> EquipmentSlot<'_> {
        EquipmentSlot(&self.slot)
    }

    pub fn coins(&self) -> bool {
        self.coins
    }

    pub fn member(&self) -> bool {
        self.member
    }

    pub fn boost(&self) -> Option<Boost> {
        boost_kind(&self.category, &self.link)
    }

    pub fn usable(&self) -> bool {
        self.category == "Item"
    }

    pub fn consumable_action(&self) -> Option<i32> {
        let link = self.link.trim().to_lowercase();
        if !self.usable() || matches!(link.as_str(), "" | "none" | "elixir" | "tonic") {
            return None;
        }
        self.meta.trim().parse().ok()
    }

    pub fn enhancement_slot(&self) -> Option<Slot> {
        Slot::of(&self.slot)
    }

    pub fn enhancement_level(&self, kind: EnhancementKind) -> Option<i32> {
        self.enhancement
            .as_ref()
            .filter(|enhancement| {
                kind == EnhancementKind {
                    pattern_id: enhancement.pattern_id.unwrap_or(0),
                    proc_id: enhancement.proc_id.unwrap_or(0),
                }
            })
            .map(|enhancement| enhancement.level)
    }
}

pub fn boost_kind(category: &str, link: &str) -> Option<Boost> {
    if !category.eq_ignore_ascii_case("ServerUse") {
        return None;
    }
    match link.to_lowercase().split("::").next()?.trim() {
        "xpboost" => Some(Boost::Xp),
        "gboost" => Some(Boost::Gold),
        "repboost" => Some(Boost::Rep),
        "cpboost" => Some(Boost::ClassPoints),
        _ => None,
    }
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempItem {
    pub item_id: i32,
    pub name: String,
    pub quantity: i32,
    pub max_stack: i32,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCount {
    pub item_id: i32,
    pub name: String,
    pub quantity: i32,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShopItem {
    #[serde(skip)]
    pub class: Option<(i32, i32)>,
    #[serde(skip)]
    pub progress: Option<(i32, i32)>,
    #[serde(skip)]
    pub slot: String,
    #[serde(skip)]
    pub link: String,
    #[serde(skip)]
    pub meta: String,
    #[serde(skip)]
    pub file: String,
    #[serde(skip)]
    pub enhancement_id: Option<i32>,
    #[serde(skip)]
    pub remaining: Option<i32>,
    pub shop_item_id: i32,
    pub item_id: i32,
    pub name: String,
    pub description: String,
    pub category: String,
    pub quantity: i32,
    pub max_stack: i32,
    pub cost: i32,
    pub coins: bool,
    pub member: bool,
    pub level: i32,
    pub faction: Option<FactionRequirement>,
    pub requirements: Vec<ItemCount>,
    #[serde(skip)]
    pub enhancement: Option<(Slot, EnhancementKind)>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
pub struct FactionRequirement {
    pub id: i32,
    pub name: String,
    pub rep: i32,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shop {
    #[serde(skip)]
    pub achievement: Option<(String, i32)>,
    pub id: i32,
    pub name: String,
    pub merge: bool,
    pub limited: bool,
    pub house: bool,
    pub items: Vec<ShopItem>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cadence {
    #[default]
    None,
    Daily,
    Weekly,
    Monthly,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RewardKind {
    #[default]
    Guaranteed,
    Choice,
    Roll,
    Random,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestReward {
    #[serde(flatten)]
    pub item: ItemCount,
    pub max_stack: i32,
    pub kind: RewardKind,
    pub drop_chance: f64,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub completed: bool,
    pub on_cooldown: bool,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quest {
    #[serde(skip)]
    pub rules: crate::QuestRules,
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

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestStatus {
    #[default]
    Available,
    InProgress,
    Done,
    WaitingForReset,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EquipmentSlot<'a>(pub &'a str);

impl EquipmentSlot<'_> {
    pub fn is_costume(self) -> bool {
        matches!(self.0, "Weapon" | "co" | "he" | "ba" | "pe")
    }

    pub fn needs_enhancement(self) -> bool {
        Slot::of(self.0).is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetType {
    Monster,
    Player,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Server {
    pub name: String,
    pub players: u32,
    #[serde(rename = "maxPlayers")]
    pub capacity: u32,
    pub online: bool,
    #[serde(rename = "membersOnly")]
    pub members: bool,
    #[serde(skip)]
    pub ping: Option<std::time::Duration>,
    #[serde(skip)]
    pub address: Option<(crate::GameHost, u16)>,
}
