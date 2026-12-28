use crate::bridge::paths;
use serde_json::Value as Json;
use std::collections::BTreeMap;

use super::{
    ItemId,
    Place::{self, *},
    Pool, Selector, Stack, Value, View, has_drop, integer, item_id, number,
};

fn path_place(path: &str) -> Option<Place> {
    match path {
        paths::BAG => Some(Bag),
        paths::TEMP => Some(Temp),
        paths::HOUSE => Some(House),
        paths::BANK | paths::BANK_ARRAY => Some(Bank),
        _ => None,
    }
}

fn raw_rows<'a>(items: impl IntoIterator<Item = &'a Stack>) -> Option<Value> {
    let rows: Vec<_> = items.into_iter().map(Stack::wire).collect();
    Some(Value::String(serde_json::to_string(&rows).ok()?))
}

fn game_object(inventory: &View<'_>, path: &str) -> Option<Value> {
    // Skua reads these whole arrays on every inventory check. Only use a
    // loaded snapshot in regular Mira, leaving individual properties to Flash.
    if let Some(place) = path_place(path) {
        return raw_rows(inventory.get(place)?.iter());
    }
    if !inventory.lite {
        return None;
    }
    if let Some(key) = path.strip_prefix(paths::INVENTORY_TREE) {
        let (id, field) = key.split_once('.')?;
        if field.is_empty() || field.contains('.') {
            return None;
        }
        let id = ItemId(id.parse().ok()?);
        // The game assigns each row to invTree[ItemID] in inventory order.
        let row = [Bag, House, Temp]
            .into_iter()
            .find_map(|place| inventory.get(place)?.by_id(id).next_back());
        let value = row.map_or(&Json::Null, |item| &item.wire()[field]);
        return Some(Value::String(value.to_string()));
    }
    let count = match path {
        paths::BAG_SLOTS => inventory.slots(Bag)?,
        paths::BANK_SLOTS => inventory.slots(Bank)?,
        paths::HOUSE_SLOTS => inventory.slots(House)?,
        paths::BANK_COUNT => inventory.used(Bank, Pool::Bag)?,
        _ => {
            let array = path.strip_suffix(".length")?;
            inventory.get(path_place(array)?)?.len() as i64
        }
    };
    Some(Value::String(count.to_string()))
}

pub(super) fn read(inventory: &View<'_>, callback: &str, args: &[Value]) -> Option<Value> {
    Some(match (callback, args) {
        ("flash.getGameObject", [Value::String(path)]) => return game_object(inventory, path),
        ("flash.callGameFunction", [Value::String(function), Value::String(class)])
            if inventory.lite && class == "InvCat" =>
        {
            let definition = match function.as_str() {
                paths::HAS_DEFINITION => Json::Bool(true),
                paths::GET_DEFINITION => serde_json::json!({"MISC_TYPES":Pool::MISC_TYPES}),
                _ => return None,
            };
            Value::String(definition.to_string())
        }
        ("skua.findItemsById", [Value::String(path), id]) => {
            return raw_rows(inventory.get(path_place(path)?)?.by_id(item_id(id)?));
        }
        ("skua.findItemsByName", [Value::String(path), Value::String(name)]) => {
            return raw_rows(inventory.get(path_place(path)?)?.containing_name(name));
        }
        ("skua.hasItem", [Value::String(name), qty, Value::Bool(temporary)]) => {
            let stacks = inventory.get(if *temporary { Temp } else { Bag })?;
            let qty = integer(qty)?;
            Value::Bool(stacks.by_trimmed_name(name).any(|item| {
                item.qty >= qty || item.text("sType").trim().eq_ignore_ascii_case("class")
            }))
        }
        ("skua.houseItemStacks", [Value::String(name)]) => {
            let stacks: Vec<_> = inventory
                .get(House)?
                .by_trimmed_name(name)
                .map(|item| {
                    let fields = ["iQty", "sType"]
                        .into_iter()
                        .filter_map(|key| Some((key.to_owned(), item.wire().get(key)?.clone())));
                    Json::Object(fields.collect())
                })
                .collect();
            Value::String(serde_json::to_string(&stacks).ok()?)
        }
        ("skua.findAddedItem", [id]) => {
            let id = item_id(id)?;
            for (place, key) in [(Bag, "inventory"), (Temp, "temporary"), (Bank, "bank")] {
                let mut rows = inventory.get(place)?.by_id(id).peekable();
                if place == Bank || rows.peek().is_some() {
                    let raw: Vec<_> = rows.map(Stack::wire).collect();
                    return Some(Value::String(
                        serde_json::to_string(&BTreeMap::from([(key, raw)])).ok()?,
                    ));
                }
            }
            return None;
        }
        ("skua.currentClassCandidates", []) => {
            let mut candidates = Vec::new();
            for item in inventory.get(Bag)?.equipped() {
                let kind = item.text("sType").to_ascii_lowercase();
                if kind.contains("class") || kind.bytes().any(|b| b == b',' || b.is_ascii_digit()) {
                    candidates.push(item);
                    if kind == "class" {
                        break;
                    }
                }
            }
            if candidates.is_empty() {
                return Some(Value::Null);
            }
            return raw_rows(candidates);
        }
        ("skua.dropReady", [query, Value::Bool(present)]) => {
            let selector = match query {
                Value::Null => return Some(Value::Bool(!present)),
                Value::String(name) if name == "*" => None,
                Value::String(name) => Some(Selector::Name(name)),
                _ => Some(Selector::Id(item_id(query)?)),
            };
            Value::Bool(has_drop(inventory.get(Drops)?, selector, 1) == *present)
        }
        ("skua.hasInventoryCategories", []) if inventory.lite || inventory.source.loaded() => {
            Value::String("true".into())
        }
        ("skua.inventoryPool", [Value::String(json)]) => {
            Value::String(Pool::of(&serde_json::from_str(json).ok()?).label().into())
        }
        ("skua.inventoryHasSpaceFor", [Value::String(json), rest @ ..]) => {
            let item = serde_json::from_str(json).ok()?;
            let purchase = matches!(rest.get(1), Some(Value::Bool(true)))
                .then(|| rest.first().and_then(integer).unwrap_or(1));
            let outgoing = match rest.get(2) {
                Some(Value::String(json)) => Some(Pool::of(&serde_json::from_str(json).ok()?)),
                _ => None,
            };
            Value::String(
                inventory
                    .source
                    .has_space_for(&item, purchase, outgoing)
                    .or(inventory.lite.then_some(false))?
                    .to_string(),
            )
        }
        ("skua.inventoryMiscSlots", []) => number(inventory.slots(Bag)?),
        ("skua.inventoryMiscUsedSlots", []) => number(inventory.used(Bag, Pool::Misc)?),
        ("skua.inventoryBagUsedSlots", []) => number(inventory.used(Bag, Pool::Bag)?),
        ("skua.freeSlots", [Value::String(kind)]) => {
            let (place, pool) = match kind.as_str() {
                "bag" => (Bag, Pool::Bag),
                "misc" => (Bag, Pool::Misc),
                "house" => (House, Pool::House),
                "bank" => (Bank, Pool::Bag),
                _ => return None,
            };
            number(
                inventory
                    .slots(place)?
                    .saturating_sub(inventory.used(place, pool)?),
            )
        }
        _ => return None,
    })
}
