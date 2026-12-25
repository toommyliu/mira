use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Event, Loader, Subscription},
    domain::{
        self,
        inventory::ItemQuery,
        rooms::Rooms,
        shops::{self, ShopItemQuery},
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
    Load {
        shop_id: i32,
    },
    LoadHairShop {
        shop_id: i32,
    },
    Current,
    Items,
    Item {
        query: ShopItemQuery,
    },
    IsOpen {
        #[serde(default, deserialize_with = "present")]
        shop_id: Option<i32>,
    },
    Close {
        #[serde(default, deserialize_with = "present")]
        shop_id: Option<i32>,
    },
    CanBuy {
        query: ShopItemQuery,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<i32>,
    },
    MaxBuyQuantity {
        query: ShopItemQuery,
    },
    Buy {
        query: ShopItemQuery,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<i32>,
    },
    Sell {
        query: ItemQuery,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<i32>,
    },
    EnhanceItem {
        query: ItemQuery,
        enhancement: String,
        special: Option<String>,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    rooms: Rooms,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Load { shop_id } => reply!(bool, shops::load(loader, subscribe, shop_id).await?),
        Request::LoadHairShop { shop_id } => {
            reply!(bool, shops::load_hair_shop(loader, shop_id).await?)
        }
        Request::Buy { query, quantity } => reply!(
            bool,
            shops::buy(loader, subscribe, &query, quantity.unwrap_or(1)).await?
        ),
        Request::Sell { query, quantity } => reply!(
            bool,
            shops::sell(loader, subscribe, &query, quantity).await?
        ),
        Request::EnhanceItem {
            query,
            enhancement,
            special,
        } => reply!(
            bool,
            shops::enhance_item(
                loader,
                subscribe,
                &query,
                rooms,
                &enhancement,
                special.as_deref()
            )
            .await?
        ),
        Request::Current => reply!(Option<shops::Shop>, shops::current(loader)?),
        Request::Items => reply!(
            Vec<shops::ShopItem>,
            shops::current(loader)?.map_or_else(Vec::new, |shop| shop.items)
        ),
        Request::Item { query } => reply!(Option<shops::ShopItem>, shops::item(loader, &query)?),
        Request::IsOpen { shop_id } => reply!(bool, bridge::shops::is_open(loader, shop_id)?),
        Request::Close { shop_id } => reply!(
            bool,
            domain::has_avatar(loader)? && bridge::shops::close(loader, shop_id)?
        ),
        Request::CanBuy { query, quantity } => {
            reply!(bool, shops::can_buy(loader, &query, quantity.unwrap_or(1))?)
        }
        Request::MaxBuyQuantity { query } => reply!(i32, shops::max_buy_quantity(loader, &query)?),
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

    #[test]
    fn a_shop_row_selects_the_listing_without_setting_the_purchase_count() {
        let request: Request = serde_json::from_value(json!({
            "op": "buy",
            "query": { "shopItemId": 9740, "itemId": 11482, "name": "Gem", "quantity": 5 }
        }))
        .unwrap();
        assert_eq!(
            request,
            Request::Buy {
                query: ShopItemQuery::ShopItemId { shop_item_id: 9740 },
                quantity: None,
            }
        );
    }

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "shops.getShop" | "shops.getItem" => Ok(Value::Null),
            "shops.isOpen" | "shops.canBuyItem" => Ok(Value::Bool(false)),
            "shops.getMaxBuyQuantity" => Ok(Value::Number(0.0)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let gem = || ShopItemQuery::Item(ItemQuery::Name("Gem".into()));
        for (request, expected) in [
            (Request::Load { shop_id: 1 }, json!(false)),
            (Request::LoadHairShop { shop_id: 1 }, json!(false)),
            (Request::Current, json!(null)),
            (Request::Items, json!([])),
            (Request::Item { query: gem() }, json!(null)),
            (Request::IsOpen { shop_id: None }, json!(false)),
            (Request::Close { shop_id: None }, json!(false)),
            (
                Request::CanBuy {
                    query: gem(),
                    quantity: None,
                },
                json!(false),
            ),
            (Request::MaxBuyQuantity { query: gem() }, json!(0)),
            (
                Request::Buy {
                    query: gem(),
                    quantity: None,
                },
                json!(false),
            ),
            (
                Request::Sell {
                    query: ItemQuery::Name("Gem".into()),
                    quantity: None,
                },
                json!(false),
            ),
            (
                Request::EnhanceItem {
                    query: ItemQuery::Name("Sword".into()),
                    enhancement: "lucky".into(),
                    special: None,
                },
                json!(false),
            ),
        ] {
            assert_eq!(
                serve(
                    &loader,
                    |wants| events.subscribe(wants),
                    Rooms::default(),
                    request.clone()
                )
                .await,
                Ok(expected),
                "{request:?}"
            );
        }
    }
}
