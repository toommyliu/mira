use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Loader},
    domain::{
        arguments::Wanted,
        house,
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
}

pub(super) fn serve(loader: &impl Loader, request: Request) -> CallResult {
    Ok(match request {
        Request::Items => reply!(Vec<Item>, house::items(loader)?),
        Request::Item { query } => reply!(Option<Item>, house::item(loader, &query)?),
        Request::Quantity { query } => reply!(i32, house::quantity(loader, &query)?),
        Request::Contains { query, quantity } => reply!(
            bool,
            match quantity.unwrap_or_default().needed() {
                Some(needed) => house::quantity(loader, &query)? >= needed,
                None => true,
            }
        ),
        Request::Slots => reply!(i32, bridge::house::get_slots(loader)?),
        Request::UsedSlots => reply!(i32, bridge::house::get_used_slots(loader)?),
        Request::AvailableSlots => reply!(i32, bridge::house::get_available_slots(loader)?),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{bridge::Value, domain::testing::FakeLoader};

    #[test]
    fn out_of_game_reads_are_empty() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "house.getItems" => Ok(Value::List(vec![])),
            "house.getItem" => Ok(Value::Null),
            "house.getQuantity"
            | "house.getSlots"
            | "house.getUsedSlots"
            | "house.getAvailableSlots" => Ok(Value::Number(0.0)),
            other => panic!("{other} was called while out of game"),
        });
        let chair = || ItemQuery::Name("Chair".into());
        for (request, expected) in [
            (Request::Items, json!([])),
            (Request::Item { query: chair() }, json!(null)),
            (Request::Quantity { query: chair() }, json!(0)),
            (
                Request::Contains {
                    query: chair(),
                    quantity: None,
                },
                json!(false),
            ),
            (Request::Slots, json!(0)),
            (Request::UsedSlots, json!(0)),
            (Request::AvailableSlots, json!(0)),
        ] {
            assert_eq!(serve(&loader, request.clone()), Ok(expected), "{request:?}");
        }
    }
}
