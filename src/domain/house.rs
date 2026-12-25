use super::inventory::{Item, ItemQuery, item_from, rows};
use crate::bridge::{self, BridgeError, Loader};

#[expect(clippy::disallowed_methods, reason = "lists every house item")]
pub(crate) fn items(loader: &impl Loader) -> Result<Vec<Item>, BridgeError> {
    Ok(rows(bridge::house::get_items(loader)?, item_from))
}

pub(crate) fn item(loader: &impl Loader, query: &ItemQuery) -> Result<Option<Item>, BridgeError> {
    Ok(item_from(bridge::house::get_item(
        loader,
        query.selector(),
    )?))
}

pub(crate) fn quantity(loader: &impl Loader, query: &ItemQuery) -> Result<i32, BridgeError> {
    bridge::house::get_quantity(loader, query.selector())
}

pub(crate) fn available_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
    bridge::house::get_available_slots(loader)
}
