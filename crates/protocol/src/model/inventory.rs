use crate::EquipmentSlot;
use serde::{Deserialize, Serialize};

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
        (EquipmentSlot::WEAPON.0, Self::Weapon),
        (EquipmentSlot::CLASS.0, Self::Class),
        (EquipmentSlot::HELM.0, Self::Helm),
        (EquipmentSlot::CAPE.0, Self::Cape),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Boost {
    Gold,
    Xp,
    Rep,
    ClassPoints,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemPool {
    Bag,
    Misc,
    Class,
    House,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize)]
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

pub struct BoostItem {
    pub name: String,
    pub kind: Boost,
    pub quantity: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempItem {
    pub item_id: i32,
    pub name: String,
    pub quantity: i32,
    pub max_stack: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCount {
    pub item_id: i32,
    pub name: String,
    pub quantity: i32,
}

impl ItemCount {
    pub fn id(&self) -> crate::ItemId {
        crate::ItemId(i64::from(self.item_id))
    }
}
