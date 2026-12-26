use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Event, Loader, Subscription},
    domain::{
        CombatCooldown,
        arguments::Wanted,
        enhancements::Slot,
        inventory::{self, Item, ItemQuery, Pool, TempItem},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Items,
    Item {
        query: ItemQuery,
    },
    Quantity {
        query: ItemQuery,
    },
    Contains {
        query: ItemQuery,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<Wanted>,
    },
    Equipped {
        query: ItemQuery,
    },
    Slots,
    UsedSlots {
        pool: Option<Pool>,
    },
    AvailableSlots {
        pool: Option<Pool>,
    },
    Equip {
        query: ItemQuery,
        wear: Option<bool>,
    },
    EquipByEnhancement {
        enhancement: String,
        special: Option<String>,
        slot: Option<Slot>,
        wear: Option<bool>,
    },
    Unequip {
        query: ItemQuery,
    },
    Wear {
        query: ItemQuery,
    },
    Use {
        query: ItemQuery,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    cooldown: &CombatCooldown,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Equip { query, wear } => reply!(
            bool,
            inventory::equip(loader, subscribe, cooldown, &query, wear.unwrap_or(false)).await?
        ),
        Request::EquipByEnhancement {
            enhancement,
            special,
            slot,
            wear,
        } => reply!(
            bool,
            inventory::equip_by_enhancement(
                loader,
                subscribe,
                cooldown,
                &enhancement,
                special.as_deref(),
                slot,
                wear.unwrap_or(false)
            )
            .await?
        ),
        Request::Unequip { query } => reply!(
            bool,
            inventory::unequip(loader, subscribe, cooldown, &query).await?
        ),
        Request::Wear { query } => reply!(
            bool,
            inventory::wear(loader, subscribe, cooldown, &query).await?
        ),
        Request::Use { query } => {
            reply!(bool, inventory::use_item(loader, subscribe, &query).await?)
        }
        Request::Items => reply!(Vec<Item>, inventory::items(loader)?),
        Request::Item { query } => reply!(Option<Item>, inventory::item(loader, &query)?),
        Request::Quantity { query } => reply!(i32, inventory::quantity(loader, &query)?),
        Request::Contains { query, quantity } => reply!(
            bool,
            match quantity.unwrap_or_default().needed() {
                Some(needed) => inventory::quantity(loader, &query)? >= needed,
                None => true,
            }
        ),
        Request::Equipped { query } => reply!(bool, inventory::is_equipped(loader, &query)?),
        Request::Slots => reply!(i32, bridge::inventory::get_slots(loader)?),
        Request::UsedSlots { pool } => reply!(
            i32,
            inventory::used_slots(loader, pool.unwrap_or_default())?
        ),
        Request::AvailableSlots { pool } => reply!(
            i32,
            inventory::available_slots(loader, pool.unwrap_or_default())?
        ),
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum TempRequest {
    Items,
    Item {
        query: ItemQuery,
    },
    Quantity {
        query: ItemQuery,
    },
    Contains {
        query: ItemQuery,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<Wanted>,
    },
}

pub(super) fn serve_temp(loader: &impl Loader, request: TempRequest) -> CallResult {
    Ok(match request {
        TempRequest::Items => reply!(Vec<TempItem>, inventory::temp_items(loader)?),
        TempRequest::Item { query } => {
            reply!(Option<TempItem>, inventory::temp_item(loader, &query)?)
        }
        TempRequest::Quantity { query } => reply!(i32, inventory::temp_quantity(loader, &query)?),
        TempRequest::Contains { query, quantity } => reply!(
            bool,
            match quantity.unwrap_or_default().needed() {
                Some(needed) => inventory::temp_quantity(loader, &query)? >= needed,
                None => true,
            }
        ),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness},
    };

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "inventory.getItems" | "tempInventory.getItems" => Ok(Value::List(vec![])),
            "inventory.getItem" | "tempInventory.getItem" => Ok(Value::Null),
            "inventory.isEquipped" => Ok(Value::Bool(false)),
            "inventory.getQuantity"
            | "tempInventory.getQuantity"
            | "inventory.getSlots"
            | "inventory.getAvailableSlots" => Ok(Value::Number(0.0)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let potion = || ItemQuery::Name("Potion".into());
        for (request, expected) in [
            (Request::Items, json!([])),
            (Request::Item { query: potion() }, json!(null)),
            (Request::Quantity { query: potion() }, json!(0)),
            (
                Request::Contains {
                    query: potion(),
                    quantity: None,
                },
                json!(false),
            ),
            (Request::Equipped { query: potion() }, json!(false)),
            (Request::Slots, json!(0)),
            (Request::AvailableSlots { pool: None }, json!(0)),
            (
                Request::Equip {
                    query: potion(),
                    wear: Some(true),
                },
                json!(false),
            ),
            (
                Request::EquipByEnhancement {
                    enhancement: "lucky".into(),
                    special: None,
                    slot: None,
                    wear: None,
                },
                json!(false),
            ),
            (Request::Unequip { query: potion() }, json!(false)),
            (Request::Wear { query: potion() }, json!(false)),
            (Request::Use { query: potion() }, json!(false)),
        ] {
            assert_eq!(
                serve(
                    &loader,
                    |wants| events.subscribe(wants),
                    &CombatCooldown::default(),
                    request.clone(),
                )
                .await,
                Ok(expected),
                "{request:?}"
            );
        }
        for (request, expected) in [
            (TempRequest::Items, json!([])),
            (TempRequest::Item { query: potion() }, json!(null)),
            (TempRequest::Quantity { query: potion() }, json!(0)),
            (
                TempRequest::Contains {
                    query: potion(),
                    quantity: Some(2.into()),
                },
                json!(false),
            ),
        ] {
            assert_eq!(
                serve_temp(&loader, request.clone()),
                Ok(expected),
                "{request:?}"
            );
        }
    }

    #[tokio::test]
    async fn counts_compare_against_the_stack_a_script_asks_for() {
        let loader = FakeLoader::new(|callback, args| {
            Ok(match callback {
                "inventory.getQuantity" | "tempInventory.getQuantity" => {
                    assert_eq!(args, [crate::bridge::from_json(json!({"itemId": 9}))]);
                    Value::Number(3.0)
                }
                "inventory.getAvailableSlots" => {
                    assert_eq!(args, [Value::String("misc".to_owned())]);
                    Value::Number(0.0)
                }
                "inventory.getUsedSlots" => {
                    assert_eq!(args, [Value::String("misc".to_owned())]);
                    Value::Number(4.0)
                }
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let cooldown = CombatCooldown::default();
        let ask = |request| serve(&loader, |wants| events.subscribe(wants), &cooldown, request);
        let item = || ItemQuery::ItemId { item_id: 9 };
        for (quantity, expected) in [
            (None, true),
            (Some(0), true),
            (Some(-1), true),
            (Some(3), true),
            (Some(4), false),
        ] {
            let quantity = quantity.map(Wanted::from);
            assert_eq!(
                ask(Request::Contains {
                    query: item(),
                    quantity
                })
                .await,
                Ok(json!(expected)),
                "{quantity:?}"
            );
            assert_eq!(
                serve_temp(
                    &loader,
                    TempRequest::Contains {
                        query: item(),
                        quantity
                    }
                ),
                Ok(json!(expected)),
                "{quantity:?}"
            );
        }
        assert_eq!(ask(Request::Quantity { query: item() }).await, Ok(json!(3)));
        assert_eq!(loader.total_calls(), 7);
        assert_eq!(
            ask(Request::AvailableSlots {
                pool: Some(Pool::Misc)
            })
            .await,
            Ok(json!(0))
        );
        assert_eq!(loader.total_calls(), 8);
        assert_eq!(
            ask(Request::UsedSlots {
                pool: Some(Pool::Misc)
            })
            .await,
            Ok(json!(4))
        );
        assert_eq!(loader.total_calls(), 9);
    }
}
