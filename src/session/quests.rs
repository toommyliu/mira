mod skua;
#[cfg(test)]
mod tests;

use mira_protocol::{
    AreaId, FactionId, ItemId, QuestId, ShopId, ShopItemId,
    state::{
        inventory::Inventory,
        quests::{Listing, Purchase, PurchaseError, QuestDefinition, Quests, Status},
        world::World,
    },
    wire::encode,
};
use serde_json::json;

use crate::bridge::{BridgeError, Value, from_json, packets::wire, paths};

fn integer(value: &Value) -> Option<i64> {
    let Value::Number(n) = value else {
        return None;
    };
    wire::whole::<i32>(*n).map(i64::from)
}

fn quest_id(value: &Value) -> Option<QuestId> {
    integer(value).map(QuestId)
}

fn turn_in_args(callback: &str, args: &[Value]) -> Option<(QuestId, ItemId, Option<i64>)> {
    let (id, reward, times) = match (callback, args) {
        ("quests.complete", [id, times, reward]) => (id, reward, Some(integer(times)?)),
        ("quests.completeMax", [id, reward]) => (id, reward, None),
        (
            "flash.callGameFunction",
            [Value::String(path), id, reward, Value::Bool(false), times],
        ) if path == paths::TRY_QUEST_COMPLETE => (id, reward, Some(integer(times)?)),
        _ => return None,
    };
    Some((quest_id(id)?, ItemId(integer(reward)?), times))
}

fn shop_id(id: i64) -> Option<ShopId> {
    (id > 0).then_some(ShopId(id))
}

fn name_matches(stored: &str, wanted: &str) -> bool {
    let stored = if wanted == wanted.trim() {
        stored.trim()
    } else {
        stored
    };
    if stored.is_ascii() && wanted.is_ascii() {
        stored.eq_ignore_ascii_case(wanted)
    } else {
        stored.to_lowercase() == wanted.to_lowercase()
    }
}

fn faction<'a>(quests: &'a Quests, query: &Value) -> Option<&'a serde_json::Value> {
    match query {
        Value::String(name) if !name.is_empty() => quests
            .factions()
            .iter()
            .find(|row| row["sName"].as_str().is_some_and(|s| name_matches(s, name))),
        _ => quests
            .faction(FactionId(integer(query)?))
            .filter(|row| row["sName"].is_string()),
    }
}

fn listing<'a>(quests: &'a Quests, selector: &Value) -> Option<&'a Listing> {
    let Value::Object(fields) = selector else {
        return None;
    };
    let items = &quests.shop()?.items;
    if let Some(value) = fields.get("shopItemId") {
        let id = ShopItemId(integer(value)?);
        return items.iter().find(|item| item.shop_item_id == id);
    }
    if let Some(Value::String(name)) = fields.get("name") {
        return items.iter().find(|item| name_matches(&item.name, name));
    }
    let id = ItemId(integer(fields.get("itemId")?)?);
    items.iter().find(|item| item.item_id == id)
}

fn purchase(
    quests: &Quests,
    item: Option<&Listing>,
    qty: &Value,
    inventory: &Inventory,
    world: &World,
) -> Result<Purchase, PurchaseError> {
    let item = item.ok_or(PurchaseError::Ineligible)?;
    let quantity = integer(qty)
        .and_then(|qty| u32::try_from(qty).ok())
        .ok_or(PurchaseError::Ineligible)?;
    quests.purchase(item, quantity, inventory, world)
}

fn row(quest: &QuestDefinition, status: Status) -> Value {
    let (slot, value) = quest.record.unzip();
    from_json(json!({
        "id":quest.id, "name":quest.name, "status":status,
        "cadence":quest.cadence(), "once":quest.once,
        "slot":slot, "value":value,
        "requirements":quest.requirements, "rewards":quest.rewards
    }))
}

pub(super) fn read(
    quests: &Quests,
    callback: &str,
    args: &[Value],
    lite: bool,
    inventory: &Inventory,
    world: &World,
) -> Option<Value> {
    let ready = world.character.initialized && inventory.loaded();
    if !lite && !ready {
        return None;
    }
    let current = |quest: &QuestDefinition| row(quest, quests.status(quest, inventory, world));
    Some(match (callback, args) {
        ("player.getFactions", []) => {
            Value::List(quests.factions().iter().cloned().map(from_json).collect())
        }
        ("player.getFaction", [query]) => faction(quests, query)
            .cloned()
            .map_or(Value::Null, from_json),
        ("player.getFactionRank" | "player.getFactionRep", [query]) => {
            let key = if callback == "player.getFactionRank" {
                "iRank"
            } else {
                "iRep"
            };
            Value::Number(
                faction(quests, query)
                    .and_then(|row| row[key].as_f64())
                    .unwrap_or(0.),
            )
        }
        ("quests.getPresence", [Value::List(ids)]) => {
            let mut result = Vec::with_capacity(ids.len());
            for id in ids {
                let present = quests.get(quest_id(id)?).is_some();
                if !present && !lite {
                    return None;
                }
                result.push(Value::Bool(present));
            }
            Value::List(result)
        }
        (
            "quests.getDropNames",
            [
                Value::List(ids),
                Value::Bool(rewards),
                Value::Bool(requirements),
            ],
        ) => {
            let mut names = Vec::new();
            for id in ids {
                let Some(quest) = quests.get(quest_id(id)?) else {
                    if !lite {
                        return None;
                    }
                    continue;
                };
                if *rewards {
                    names.extend(
                        quest
                            .rewards
                            .iter()
                            .map(|reward| Value::String(reward.item.name.clone())),
                    );
                }
                if *requirements {
                    names.extend(
                        quest
                            .requirements
                            .iter()
                            .map(|item| Value::String(item.name.clone())),
                    );
                }
            }
            Value::List(names)
        }
        ("quests.getHistory" | "quests.isAvailable" | "quests.getMaxTurnIns", [arg]) => {
            let quest = quests.get(quest_id(arg)?);
            if !lite && quest.is_none() {
                return None;
            }
            match callback {
                "quests.getHistory" => {
                    quest.map_or(Value::Null, |q| from_json(json!(quests.history(q))))
                }
                "quests.isAvailable" => Value::Bool(
                    ready
                        && quest.is_some_and(|q| {
                            quests.availability(q, inventory, world) == Status::Available
                        }),
                ),
                _ => Value::Number(
                    quest
                        .filter(|_| ready)
                        .map_or(0, |q| quests.max_turn_ins(q, inventory))
                        as f64,
                ),
            }
        }
        ("shops.getShop", []) if lite || quests.shop().is_some() => from_json(json!(quests.shop())),
        ("shops.getItem", [selector]) if lite || quests.shop().is_some() => {
            from_json(json!(listing(quests, selector)))
        }
        // Flash can abandon a quest or dismiss a popup without sending a packet.
        _ if !lite => return None,
        _ if callback.starts_with("flash.")
            || matches!(callback, "skua.activeQuests" | "skua.completedQuests") =>
        {
            return skua::read(quests, inventory, ready, callback, args);
        }
        ("quests.get", [arg]) => quests.get(quest_id(arg)?).map_or(Value::Null, current),
        ("quests.getLoaded", []) => Value::List(quests.loaded().map(current).collect()),
        ("quests.getAccepted", []) => Value::List(
            quests
                .accepted_quests()
                .map(|q| row(q, Status::InProgress))
                .collect(),
        ),
        ("quests.isInProgress", [arg]) => Value::Bool(quests.accepted(quest_id(arg)?)),
        ("quests.canComplete", [arg]) => {
            let id = quest_id(arg)?;
            Value::Bool(
                ready
                    && quests.accepted(id)
                    && quests
                        .get(id)
                        .is_some_and(|q| quests.max_turn_ins(q, inventory) > 0),
            )
        }
        ("quests.getEligibility", [Value::List(ids)]) => {
            let mut actions = Vec::new();
            if ready {
                for arg in ids {
                    let id = quest_id(arg)?;
                    if id.0 <= 0 {
                        continue;
                    }
                    let (action, choice) = match quests.get(id) {
                        None => ("load", None),
                        Some(quest) => match quests.status(quest, inventory, world) {
                            Status::Available => ("accept", None),
                            Status::InProgress if quests.max_turn_ins(quest, inventory) > 0 => {
                                ("complete", Some(quest.needs_choice()))
                            }
                            _ => continue,
                        },
                    };
                    let mut fields = std::collections::BTreeMap::from([
                        ("id".into(), arg.clone()),
                        ("action".into(), Value::from(action)),
                    ]);
                    if let Some(choice) = choice {
                        fields.insert("needsChoice".into(), Value::Bool(choice));
                    }
                    actions.push(Value::Object(fields));
                }
            }
            Value::List(actions)
        }
        ("skua.questReady", [id, Value::Bool(expected)]) => {
            Value::Bool(!world.playing() || quests.accepted(quest_id(id)?) == *expected)
        }
        ("skua.questRangeReady", [start, end, initial]) => Value::Bool(
            !world.playing()
                || quests.loaded().len() as i64 > integer(initial)?
                || quests.loaded_in_range(QuestId(integer(start)?), QuestId(integer(end)?)),
        ),
        ("shops.isOpen", [id]) => Value::Bool(quests.shop_open(shop_id(integer(id)?))),
        ("shops.getMaxBuyQuantity", [selector]) => {
            let Some(item) = listing(quests, selector) else {
                return Some(Value::Number(0.0));
            };
            Value::Number(item.max_buy_quantity(inventory, &world.character)? as f64)
        }
        ("shops.canBuyItem", [selector, qty]) => {
            let item = listing(quests, selector);
            Value::Bool(match purchase(quests, item, qty, inventory, world) {
                Ok(_) => true,
                Err(PurchaseError::Ineligible) => false,
                Err(PurchaseError::Unsupported) => return None,
            })
        }
        _ => return None,
    })
}

pub(super) fn action(
    quests: &mut Quests,
    area: AreaId,
    callback: &str,
    args: &[Value],
    inventory: &Inventory,
    world: &World,
    send: impl FnOnce(String) -> Result<(), BridgeError>,
) -> Option<Result<Value, BridgeError>> {
    let refused = Some(Ok(Value::Bool(false)));
    let ready = world.character.initialized && inventory.loaded();
    let buy = |item, qty| {
        purchase(quests, item, qty, inventory, world)
            .map(|p| encode::buy_item(area, p.item, p.shop, p.listing, p.quantity))
    };
    let (packet, result) = match (callback, args) {
        ("quests.load", [Value::String(ids), Value::Bool(_)]) => {
            let Some(batch) = ids
                .split(',')
                .map(|id| {
                    id.parse::<i32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .map(|n| QuestId(i64::from(n)))
                })
                .collect::<Option<Vec<_>>>()
            else {
                return Some(Ok(Value::String("blocked".into())));
            };
            (
                encode::get_quests(area, &batch),
                Value::String("sent".into()),
            )
        }
        ("quests.accept", [arg]) => {
            let id = quest_id(arg)?;
            if !ready
                || !quests
                    .get(id)
                    .is_some_and(|q| quests.status(q, inventory, world) == Status::Available)
            {
                return refused;
            }
            (encode::accept_quest(area, id), Value::Bool(true))
        }
        _ if let Some((id, reward, requested)) = turn_in_args(callback, args) => {
            let answer = |code: &'static str| match callback {
                "quests.complete" => Value::Bool(code == "sent"),
                "quests.completeMax" => Value::from(code),
                _ => Value::from("null"),
            };
            let Some(quest) = quests.get(id).filter(|_| ready && quests.accepted(id)) else {
                return Some(Ok(answer("ineligible")));
            };
            let limit = quests.max_turn_ins(quest, inventory);
            // CoreBots passes maximumQuestTurnIns straight back for itemless quests.
            let times = match requested {
                Some(-1)
                    if callback == "flash.callGameFunction" && quest.requirements.is_empty() =>
                {
                    1
                }
                _ => requested.unwrap_or(limit),
            };
            if !(1..=limit).contains(&times) {
                return Some(Ok(answer("ineligible")));
            }
            let choice = if quest.needs_choice() {
                if !quest.offers(reward) {
                    return Some(Ok(answer("blocked")));
                }
                Some(reward)
            } else {
                None
            };
            (
                encode::try_quest_complete(area, id, choice, times),
                answer("sent"),
            )
        }
        ("quests.abandon", [arg]) => return Some(Ok(Value::Bool(quests.abandon(quest_id(arg)?)))),
        ("flash.callGameFunction", [Value::String(function), arg])
            if function == paths::ABANDON_QUEST =>
        {
            quests.abandon(quest_id(arg)?);
            return Some(Ok(Value::from("null")));
        }
        ("quests.fakeComplete", [arg]) => {
            return Some(Ok(Value::Bool(quests.fake_complete(quest_id(arg)?))));
        }
        ("shops.close", [arg]) => {
            return Some(Ok(Value::Bool(quests.close_shop(shop_id(integer(arg)?)))));
        }
        ("shops.load", [arg]) => {
            let Some(id) = shop_id(integer(arg)?) else {
                return Some(Ok(Value::Undefined));
            };
            (encode::load_shop(area, id), Value::Undefined)
        }
        ("shops.buy", [selector, qty]) => match buy(listing(quests, selector), qty) {
            Ok(packet) => (packet, Value::Bool(true)),
            Err(PurchaseError::Ineligible) => return refused,
            Err(PurchaseError::Unsupported) => return None,
        },
        ("flash.callGameFunction", [Value::String(function), request])
            if function == paths::BUY_ITEM_WITH_QUANTITY =>
        {
            let result = Value::from("null");
            let Some((item, qty)) =
                skua::purchase_selection(quests, inventory, request).filter(|_| ready)
            else {
                return Some(Ok(result));
            };
            match buy(Some(item), qty) {
                Ok(packet) => (packet, result),
                Err(PurchaseError::Ineligible) => return Some(Ok(result)),
                Err(PurchaseError::Unsupported) => return None,
            }
        }
        _ => return None,
    };
    Some(send(packet).map(|()| result))
}
