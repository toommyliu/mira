use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{Event, Loader, Subscription},
    domain::{
        self,
        arguments::Wanted,
        drops,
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
    Items,
    Item {
        query: ItemQuery,
    },
    Contains {
        query: Option<ItemQuery>,
        #[serde(default, deserialize_with = "present")]
        quantity: Option<Wanted>,
    },
    Accept {
        query: ItemQuery,
    },
    Reject {
        query: ItemQuery,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Accept { query } => reply!(bool, drops::accept(loader, subscribe, &query).await?),
        Request::Contains { query, quantity } => reply!(
            bool,
            drops::contains(loader, query.as_ref(), quantity.unwrap_or_default())?
        ),
        Request::Items => reply!(Vec<Item>, drops::items(loader)?),
        Request::Item { query } => reply!(Option<Item>, drops::item(loader, &query)?),
        Request::Reject { query } => reply!(
            bool,
            domain::has_avatar(loader)? && drops::reject(loader, &query)?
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
    async fn each_drop_check_asks_the_loader_for_one_flag() {
        let events = Events::default();
        for (query, selector) in [
            (json!(null), json!(null)),
            (json!("*"), json!({"name": "*"})),
            (json!({"itemId": 42}), json!({"itemId": 42})),
        ] {
            let loader = FakeLoader::new(move |callback, args| {
                assert_eq!(callback, "drops.contains");
                assert_eq!(
                    args,
                    &[
                        crate::bridge::from_json(selector.clone()),
                        Value::Number(1.0)
                    ]
                );
                Ok(Value::Bool(true))
            });
            let request = serde_json::from_value(json!({"op":"contains", "query":query})).unwrap();
            assert_eq!(
                serve(&loader, |wants| events.subscribe(wants), request).await,
                Ok(json!(true))
            );
            assert_eq!(loader.total_calls(), 1);
        }
    }

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" | "drops.contains" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "drops.getItem" => Ok(Value::Null),
            "drops.getItems" => Ok(Value::List(vec![])),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let gem = || ItemQuery::Name("Gem".into());
        for (request, expected) in [
            (Request::Items, json!([])),
            (Request::Item { query: gem() }, json!(null)),
            (
                Request::Contains {
                    query: Some(gem()),
                    quantity: None,
                },
                json!(false),
            ),
            (Request::Accept { query: gem() }, json!(false)),
            (Request::Reject { query: gem() }, json!(false)),
        ] {
            assert_eq!(
                serve(&loader, |wants| events.subscribe(wants), request.clone()).await,
                Ok(expected),
                "{request:?}"
            );
        }
    }
}
