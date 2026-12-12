use serde::Deserialize;
use serde_json::json;

use super::calls::Reply;
use crate::{
    bridge::{self, Event, Loader, Subscription},
    domain::{
        self, CombatCooldown,
        enhancements::Slot,
        inventory::{self, ItemQuery, Pool},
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
        quantity: Option<i32>,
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
) -> Reply {
    Ok(match request {
        Request::Equip { query, wear } => {
            json!(
                inventory::equip(loader, subscribe, cooldown, &query, wear.unwrap_or(false))
                    .await?
            )
        }
        Request::EquipByEnhancement {
            enhancement,
            special,
            slot,
            wear,
        } => json!(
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
        Request::Unequip { query } => {
            json!(inventory::unequip(loader, subscribe, cooldown, &query).await?)
        }
        Request::Wear { query } => {
            json!(inventory::wear(loader, subscribe, cooldown, &query).await?)
        }
        Request::Use { query } => json!(inventory::use_item(loader, subscribe, &query).await?),
        Request::Quantity { query } => json!(inventory::quantity(loader, &query)?),
        Request::Contains { query, quantity } => {
            json!(inventory::quantity(loader, &query)? >= quantity.unwrap_or(1).max(1))
        }
        Request::Equipped { query } => json!(inventory::equipped(loader, &query)?),
        Request::Items if !domain::has_avatar(loader)? => json!([]),
        Request::Item { .. } if !domain::has_avatar(loader)? => json!(null),
        Request::Slots | Request::UsedSlots { .. } | Request::AvailableSlots { .. }
            if !domain::has_avatar(loader)? =>
        {
            json!(0)
        }
        Request::Items => json!(inventory::items(loader)?),
        Request::Item { query } => json!(inventory::item(loader, &query)?),
        Request::Slots => json!(bridge::inventory::get_slots(loader)?),
        Request::UsedSlots { pool } => {
            json!(inventory::used_slots(loader, pool.unwrap_or_default())?)
        }
        Request::AvailableSlots { pool } => {
            json!(inventory::available_slots(
                loader,
                pool.unwrap_or_default()
            )?)
        }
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
        quantity: Option<i32>,
    },
}

pub(super) fn serve_temp(loader: &impl Loader, request: TempRequest) -> Reply {
    Ok(match request {
        TempRequest::Quantity { query } => json!(inventory::temp_quantity(loader, &query)?),
        TempRequest::Contains { query, quantity } => {
            json!(inventory::temp_quantity(loader, &query)? >= quantity.unwrap_or(1).max(1))
        }
        TempRequest::Items if !domain::has_avatar(loader)? => json!([]),
        TempRequest::Item { .. } if !domain::has_avatar(loader)? => json!(null),
        TempRequest::Items => json!(inventory::temp_items(loader)?),
        TempRequest::Item { query } => json!(inventory::temp_item(loader, &query)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness},
    };

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" | "inventory.isEquipped" => {
                Ok(Value::Bool(false))
            }
            "inventory.getQuantity" => Ok(Value::Number(0.0)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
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
                    quantity: Some(2),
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
                "player.hasAvatar" => Value::Bool(true),
                "inventory.getQuantity" => match args[1] {
                    Value::Bool(false) => Value::Number(3.0),
                    Value::Bool(true) => Value::Number(2.0),
                    _ => panic!("missing stack selector"),
                },
                "inventory.isEquipped" => Value::Bool(true),
                "inventory.getSlots" => Value::Number(30.0),
                "inventory.getUsedSlots" => Value::Number(32.0),
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let cooldown = CombatCooldown::default();
        let ask = |request| serve(&loader, |wants| events.subscribe(wants), &cooldown, request);
        let item = || ItemQuery::ItemId { item_id: 9 };
        for (quantity, expected, temp) in [
            (None, true, true),
            (Some(0), true, true),
            (Some(3), true, false),
            (Some(4), false, false),
        ] {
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
                Ok(json!(temp)),
                "{quantity:?}"
            );
        }
        assert_eq!(ask(Request::Quantity { query: item() }).await, Ok(json!(3)));
        assert_eq!(
            serve_temp(&loader, TempRequest::Quantity { query: item() }),
            Ok(json!(2))
        );
        assert_eq!(
            ask(Request::Equipped { query: item() }).await,
            Ok(json!(true))
        );
        assert_eq!(loader.count("inventory.getQuantity"), 10);
        assert_eq!(loader.total_calls(), 11);
        assert_eq!(
            ask(Request::AvailableSlots {
                pool: Some(Pool::Misc)
            })
            .await,
            Ok(json!(0))
        );
    }
}
