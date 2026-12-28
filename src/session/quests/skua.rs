use super::{
    Inventory, ItemId, Listing, QuestDefinition, QuestId, Quests, ShopItemId, Value, integer,
    quest_id,
};
use crate::bridge::paths;
use serde_json::{Value as Json, json};

pub(super) fn read(
    quests: &Quests,
    inventory: &Inventory,
    ready: bool,
    callback: &str,
    args: &[Value],
) -> Option<Value> {
    let complete = |quest: &QuestDefinition| quests.max_turn_ins(quest, inventory) > 0;
    let row = |quest: &QuestDefinition| {
        let mut data = quest.wire.clone();
        data["status"] = if quests.accepted(quest.id) {
            if complete(quest) {
                QuestDefinition::READY_TO_TURN_IN
            } else {
                QuestDefinition::IN_PROGRESS
            }
            .into()
        } else {
            Json::Null
        };
        data
    };
    let result = match (callback, args) {
        ("skua.activeQuests" | "skua.completedQuests", []) => {
            let completed = callback == "skua.completedQuests";
            Json::Array(
                quests
                    .accepted_quests()
                    .filter(|q| !completed || complete(q))
                    .map(row)
                    .collect(),
            )
        }
        ("flash.getGameObject", [Value::String(path)]) => match path.as_str() {
            name if name.starts_with("uoPref.") => {
                json!(quests.social_preference(name.strip_prefix("uoPref.")?)?)
            }
            paths::ACCESS_LEVEL => json!(quests.access_level()),
            paths::FACTIONS => json!(quests.factions()),
            paths::SHOP_ID => json!(quests.shop().map(|shop| shop.id)),
            paths::SHOP_NAME => json!(quests.shop().map(|shop| &shop.name)),
            paths::SHOP_ITEMS => {
                let items: Vec<_> = quests
                    .shop()
                    .into_iter()
                    .flat_map(|shop| &shop.items)
                    .map(|item| &item.wire)
                    .collect();
                return Some(Value::String(serde_json::to_string(&items).ok()?));
            }
            _ if let Some(key) = path.strip_prefix(paths::SHOP) => {
                let shop = quests.shop();
                let achievement = shop.and_then(|shop| shop.achievement.as_ref());
                match key {
                    ".iIndex" => json!(achievement.map(|(_, index)| index)),
                    ".sField" => json!(achievement.map(|(field, _)| field)),
                    ".reqItems" => json!(shop.and_then(|shop| shop.required_item)),
                    _ => return None,
                }
            }
            paths::QUESTS => Json::Object(
                quests
                    .loaded()
                    .map(|q| (q.id.0.to_string(), row(q)))
                    .collect(),
            ),
            _ => {
                let id = path
                    .strip_prefix(paths::QUESTS)?
                    .strip_prefix('.')?
                    .parse()
                    .ok()?;
                quests.get(QuestId(id)).map_or(Json::Null, row)
            }
        },
        ("flash.callGameFunction", [Value::String(function), arg])
            if function == paths::MAX_QUEST_TURN_INS =>
        {
            let quest = quests.get(quest_id(arg)?).filter(|_| ready);
            json!(quest.map_or(0, |q| quests.turn_ins_held(q, inventory).unwrap_or(-1)))
        }
        ("flash.callGameFunction", [Value::String(function), slot])
            if function == paths::QUEST_VALUE =>
        {
            json!(quests.value(integer(slot)?))
        }
        ("flash.callGameFunction", [Value::String(function), field, bit])
            if function == paths::ACHIEVEMENT =>
        {
            let achieved = match field {
                Value::String(field) => quests.achievement(field, integer(bit)?),
                _ => None,
            };
            json!(achieved.map_or(-1, i32::from))
        }
        _ => return None,
    };
    Some(Value::String(result.to_string()))
}

fn id(value: &Value) -> Option<i64> {
    match value {
        Value::String(text) => text.trim().parse::<i32>().ok().map(i64::from),
        _ => integer(value),
    }
}

pub(super) fn purchase_selection<'a>(
    quests: &'a Quests,
    inventory: &Inventory,
    request: &'a Value,
) -> Option<(&'a Listing, &'a Value)> {
    let Value::Object(fields) = request else {
        return None;
    };
    if !matches!(
        fields.get("accept")?,
        Value::Number(1.0) | Value::Bool(true)
    ) {
        return None;
    }
    let Value::Object(selected) = fields.get("iSel")? else {
        return None;
    };
    let shop = quests.shop()?;
    let item = ItemId(id(selected.get("ItemID")?)?);
    let listing = ShopItemId(id(selected.get("ShopItemID")?)?);
    if fields.get("ItemID").is_some_and(|v| id(v) != Some(item.0))
        || fields
            .get("ShopItemID")
            .is_some_and(|v| id(v) != Some(listing.0))
        || [fields, selected]
            .iter()
            .any(|row| row.get("ShopID").is_some_and(|v| id(v) != Some(shop.id.0)))
        || shop
            .required_item
            .is_some_and(|id| inventory.held_quantity(id.0) < 1)
    {
        return None;
    }
    let mut matches = shop.items.iter().filter(|row| row.shop_item_id == listing);
    let row = matches.next()?;
    if row.item_id != item || matches.next().is_some() {
        return None;
    }
    Some((row, fields.get("iQty")?))
}
