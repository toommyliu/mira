use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Event, Loader, Subscription},
    domain::{
        arguments::Wanted,
        bank,
        inventory::{Item, ItemQuery},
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
    Load,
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
    Slots,
    UsedSlots,
    AvailableSlots,
    IsOpen,
    Open,
    Deposit {
        query: ItemQuery,
    },
    Withdraw {
        query: ItemQuery,
    },
    Swap {
        inventory_query: ItemQuery,
        bank_query: ItemQuery,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Load => reply!(bool, bank::load(loader).await?),
        Request::Items => reply!(Vec<Item>, bank::items(loader).await?),
        Request::Item { query } => reply!(Option<Item>, bank::item(loader, &query).await?),
        Request::Quantity { query } => reply!(
            i32,
            bank::item(loader, &query)
                .await?
                .map_or(0, |item| item.quantity)
        ),
        Request::Contains { query, quantity } => reply!(
            bool,
            match quantity.unwrap_or_default().needed() {
                Some(needed) => bank::item(loader, &query)
                    .await?
                    .is_some_and(|item| item.quantity >= needed),
                None => true,
            }
        ),
        Request::Open => reply!(bool, bank::open(loader).await?),
        Request::Deposit { query } => reply!(bool, bank::deposit(loader, subscribe, &query).await?),
        Request::Withdraw { query } => {
            reply!(bool, bank::withdraw(loader, subscribe, &query).await?)
        }
        Request::Swap {
            inventory_query,
            bank_query,
        } => reply!(
            bool,
            bank::swap(loader, subscribe, &inventory_query, &bank_query).await?
        ),
        Request::IsOpen => reply!(bool, bridge::bank::is_open(loader)?),
        Request::Slots => reply!(i32, bridge::bank::get_slots(loader)?),
        Request::UsedSlots => reply!(i32, bridge::bank::get_used_slots(loader)?),
        Request::AvailableSlots => reply!(i32, bridge::bank::get_available_slots(loader)?),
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
            "auth.isLoggedIn" | "bank.isOpen" => Ok(Value::Bool(false)),
            "bank.getSlots" | "bank.getUsedSlots" | "bank.getAvailableSlots" => {
                Ok(Value::Number(0.0))
            }
            "player.getReadiness" => Ok(readiness(false, false, false)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let gem = || ItemQuery::Name("Gem".into());
        for (request, expected) in [
            (Request::Load, json!(false)),
            (Request::Items, json!([])),
            (Request::Item { query: gem() }, json!(null)),
            (Request::Quantity { query: gem() }, json!(0)),
            (
                Request::Contains {
                    query: gem(),
                    quantity: None,
                },
                json!(false),
            ),
            (Request::Slots, json!(0)),
            (Request::UsedSlots, json!(0)),
            (Request::AvailableSlots, json!(0)),
            (Request::IsOpen, json!(false)),
            (Request::Open, json!(false)),
            (Request::Deposit { query: gem() }, json!(false)),
            (Request::Withdraw { query: gem() }, json!(false)),
            (
                Request::Swap {
                    inventory_query: gem(),
                    bank_query: gem(),
                },
                json!(false),
            ),
        ] {
            assert_eq!(
                serve(&loader, |wants| events.subscribe(wants), request.clone()).await,
                Ok(expected),
                "{request:?}"
            );
        }
    }
}
