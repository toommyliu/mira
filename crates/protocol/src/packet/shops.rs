use serde::Deserialize;

use super::{Format, Packet};
use crate::fields;

#[derive(Deserialize)]
pub struct LoadShopPacket {
    pub shopinfo: Option<ShopInfo>,
}

#[derive(Deserialize)]
pub struct ShopInfo {
    #[serde(rename = "ShopID", default, deserialize_with = "fields::integer")]
    pub id: Option<i32>,
}

impl Packet for LoadShopPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "loadShop";
}

#[derive(Deserialize)]
pub struct BuyItemPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "bitSuccess", default, deserialize_with = "fields::flag")]
    pub success: bool,
}

impl Packet for BuyItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "buyItem";
}

#[derive(Deserialize)]
pub struct SellItemPacket {
    #[serde(rename = "CharItemID", default, deserialize_with = "fields::integer")]
    pub char_item_id: Option<i64>,
}

impl Packet for SellItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "sellItem";
}

#[derive(Deserialize)]
pub struct EnhanceItemPacket {
    #[serde(rename = "ItemIDs", default)]
    pub item_ids: Vec<serde_json::Value>,
    #[serde(rename = "EnhPID", default, deserialize_with = "fields::integer")]
    pub pattern_id: Option<i32>,
    #[serde(rename = "ProcID", default, deserialize_with = "fields::integer")]
    pub proc_id: Option<i32>,
}

impl Packet for EnhanceItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "enhanceItemShop";
}
