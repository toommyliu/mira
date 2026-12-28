use std::time::Duration;

use serde::Deserialize;

use super::{Format, Packet};
use crate::fields;

/// How long scripts wait for a reply to an inventory action, including a purchase.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
pub struct AddItemsPacket {
    #[serde(default, deserialize_with = "added_items")]
    pub items: Vec<AddedItem>,
}

fn added_items<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<AddedItem>, D::Error> {
    Ok(fields::keyed::<_, String, AddedItem>(input)?
        .into_iter()
        .map(|(key, mut item)| {
            item.key_id = key.trim().parse().ok();
            item
        })
        .collect())
}

impl Packet for AddItemsPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "addItems";
}

#[derive(Deserialize)]
pub struct AddedItem {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "fields::text")]
    pub name: String,
    #[serde(rename = "iQty", default, deserialize_with = "fields::integer")]
    pub quantity: Option<i32>,
    #[serde(rename = "bTemp", default, deserialize_with = "temp_flag")]
    pub temp: Option<bool>,
    #[serde(rename = "bBank", default, deserialize_with = "fields::flag")]
    pub banked: bool,
    #[serde(rename = "sType", default, deserialize_with = "fields::text")]
    pub category: String,
    #[serde(skip)]
    pub key_id: Option<i32>,
}

fn temp_flag<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    fields::flag(input).map(Some)
}

#[derive(Deserialize)]
pub struct EquipItemPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(default, deserialize_with = "fields::integer")]
    pub uid: Option<i32>,
}

impl Packet for EquipItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "equipItem";
}

#[derive(Deserialize)]
pub struct UnequipItemPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(default, deserialize_with = "fields::integer")]
    pub uid: Option<i32>,
}

impl Packet for UnequipItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "unequipItem";
}

#[derive(Deserialize)]
pub struct WearItemPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(default, deserialize_with = "fields::integer")]
    pub uid: Option<i32>,
    #[serde(default, deserialize_with = "fields::flag")]
    pub success: bool,
}

impl Packet for WearItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "wearItem";
}

#[derive(Deserialize)]
pub struct SeiaPacket {
    #[serde(rename = "iRes", default, deserialize_with = "fields::flag")]
    pub accepted: bool,
    #[serde(default)]
    pub o: Option<SeiaAction>,
}

#[derive(Deserialize)]
pub struct SeiaAction {
    #[serde(default, deserialize_with = "fields::integer")]
    pub id: Option<i32>,
}

impl Packet for SeiaPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "seia";
}

#[derive(Deserialize)]
pub struct TurnInPacket {
    #[serde(rename = "sItems", default, deserialize_with = "fields::text")]
    items: String,
}

impl Packet for TurnInPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "turnIn";
}

impl TurnInPacket {
    pub fn took(&self, item_id: i32) -> bool {
        self.items.split(',').any(|entry| {
            entry
                .split(':')
                .next()
                .and_then(|id| id.trim().parse::<i32>().ok())
                == Some(item_id)
        })
    }
}

fn bank_char_id<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<i64>, D::Error> {
    Ok(fields::integer(input)?.filter(|&id| id > 0))
}

fn bank_flag<'de, D: serde::Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(text) => text == "1" || text.eq_ignore_ascii_case("true"),
        value => crate::flex::bool(value).unwrap_or(false),
    })
}

fn optional_bank_flag<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<bool>, D::Error> {
    bank_flag(input).map(Some)
}

fn bank_success<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Flags {
        #[serde(default, deserialize_with = "optional_bank_flag")]
        success: Option<bool>,
        #[serde(default, deserialize_with = "optional_bank_flag")]
        b_success: Option<bool>,
        #[serde(default, deserialize_with = "optional_bank_flag")]
        bit_success: Option<bool>,
    }

    let flags = Flags::deserialize(input)?;
    Ok([flags.success, flags.b_success, flags.bit_success]
        .into_iter()
        .flatten()
        .reduce(|a, b| a && b))
}

#[derive(Deserialize)]
pub struct BankFromInvPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "CharItemID", default, deserialize_with = "bank_char_id")]
    pub char_item_id: Option<i64>,
    #[serde(rename = "bSuccess", default, deserialize_with = "bank_flag")]
    pub success: bool,
}

impl Packet for BankFromInvPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "bankFromInv";
}

#[derive(Deserialize)]
pub struct BankToInvPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "CharItemID", default, deserialize_with = "bank_char_id")]
    pub char_item_id: Option<i64>,
    #[serde(flatten, deserialize_with = "bank_success")]
    pub success: Option<bool>,
}

impl Packet for BankToInvPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "bankToInv";
}

#[derive(Deserialize)]
pub struct BankSwapInvPacket {
    #[serde(rename = "invItemID", default, deserialize_with = "fields::integer")]
    pub inventory_item_id: Option<i32>,
    #[serde(
        rename = "invCharItemID",
        default,
        deserialize_with = "fields::integer"
    )]
    pub inventory_char_item_id: Option<i64>,
    #[serde(rename = "bankItemID", default, deserialize_with = "fields::integer")]
    pub bank_item_id: Option<i32>,
    #[serde(
        rename = "bankCharItemID",
        default,
        deserialize_with = "fields::integer"
    )]
    pub bank_char_item_id: Option<i64>,
    #[serde(flatten, deserialize_with = "bank_success")]
    pub success: Option<bool>,
}

impl Packet for BankSwapInvPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "bankSwapInv";
}

#[derive(Deserialize)]
pub struct GetDropPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "bSuccess", default, deserialize_with = "fields::flag")]
    pub success: bool,
}

impl Packet for GetDropPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "getDrop";
}

#[derive(Deserialize)]
pub struct DropItemPacket {
    #[serde(default, deserialize_with = "fields::values")]
    pub items: Vec<DroppedItem>,
}

impl Packet for DropItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "dropItem";
}

#[derive(Deserialize)]
pub struct DroppedItem {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    pub item_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "fields::text")]
    pub name: String,
    #[serde(rename = "iQty", default, deserialize_with = "fields::integer")]
    pub quantity: Option<i32>,
}

#[derive(Deserialize)]
pub struct AcceptQuestPacket {
    #[serde(rename = "QuestID", default, deserialize_with = "fields::integer")]
    pub quest_id: Option<i32>,
    #[serde(rename = "bSuccess", default, deserialize_with = "fields::flag")]
    pub success: bool,
}

impl Packet for AcceptQuestPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "acceptQuest";
}

#[derive(Deserialize)]
pub struct CompleteQuestPacket {
    #[serde(rename = "QuestID", default, deserialize_with = "fields::integer")]
    pub quest_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "fields::text")]
    pub name: String,
    #[serde(rename = "bSuccess", default, deserialize_with = "fields::flag")]
    pub success: bool,
}

impl Packet for CompleteQuestPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "ccqr";
}
