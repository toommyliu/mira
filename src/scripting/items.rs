use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    bridge::{Event, Loader, Subscription},
    domain::{arguments::Wanted, inventory::ItemQuery, items},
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
        quantity: Option<Wanted>,
    },
    Ensure {
        query: ItemQuery,
        quantity: Option<Wanted>,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Contains { query, quantity } => reply!(
            bool,
            items::contains(loader, &query, quantity.unwrap_or_default()).await?
        ),
        Request::Ensure { query, quantity } => reply!(
            items::Ensured,
            items::ensure(loader, subscribe, &query, quantity.unwrap_or_default()).await?
        ),
    })
}
