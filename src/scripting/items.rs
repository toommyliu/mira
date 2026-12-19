use serde::Deserialize;
use serde_json::json;

use super::calls::CallResult;
use crate::{
    bridge::{Event, Loader, Subscription},
    domain::{inventory::ItemQuery, items},
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Contains {
        query: ItemQuery,
        quantity: Option<i32>,
    },
    Ensure {
        query: ItemQuery,
        quantity: Option<i32>,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    let wanted = |quantity: Option<i32>| quantity.unwrap_or(1).max(1);
    Ok(match request {
        Request::Contains { query, quantity } => {
            json!(items::contains(loader, &query, wanted(quantity)).await?)
        }
        Request::Ensure { query, quantity } => {
            json!(items::ensure(loader, subscribe, &query, wanted(quantity)).await?)
        }
    })
}
