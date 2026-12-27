use super::inventory::{EnhancementKind, ItemCount, Slot};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShopItem {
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FactionRequirement {
    pub id: i32,
    pub name: String,
    pub rep: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shop {
    pub id: i32,
    pub name: String,
    pub merge: bool,
    pub limited: bool,
    pub house: bool,
    pub items: Vec<ShopItem>,
}
