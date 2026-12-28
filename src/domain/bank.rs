use std::time::Duration;

pub(crate) use mira_protocol::packet::inventory::{
    BankFromInvPacket, BankSwapInvPacket, BankToInvPacket,
};

use super::{
    arrive, house,
    inventory::{self, BoostItem, Item, ItemQuery, boost_item_from, by_id, item_from, reply, rows},
    wait_until_ready,
};
use crate::bridge::{self, BridgeError, Event, Loader, Packets, Subscription};

const LOAD_TIMEOUT: Duration = Duration::from_secs(10);
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) async fn load(loader: &impl Loader) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    if bridge::bank::is_loaded(loader)? {
        return Ok(true);
    }
    bridge::bank::load_items(loader)?;
    Ok(super::on_progress(loader, super::POLL, LOAD_TIMEOUT, || {
        if super::readiness(loader)? == super::Readiness::Offline {
            return Ok(Some(false));
        }
        if let Some(error) = loader.bank_error() {
            return Err(error);
        }
        Ok(bridge::bank::is_loaded(loader)?.then_some(true))
    })
    .await?
    .unwrap_or(false))
}

#[expect(clippy::disallowed_methods, reason = "lists every banked item")]
pub(crate) async fn items(loader: &impl Loader) -> Result<Vec<Item>, BridgeError> {
    if !load(loader).await? {
        return Ok(Vec::new());
    }
    Ok(rows(bridge::bank::get_items(loader)?, item_from))
}

#[expect(
    clippy::disallowed_methods,
    reason = "boost selection compares all banked candidates"
)]
pub(crate) async fn boost_items(
    loader: &impl Loader,
) -> Result<Option<Vec<BoostItem>>, BridgeError> {
    if !load(loader).await? {
        return Ok(None);
    }
    Ok(Some(rows(
        bridge::bank::get_boost_candidates(loader)?,
        boost_item_from,
    )))
}

pub(crate) async fn item(
    loader: &impl Loader,
    query: &ItemQuery,
) -> Result<Option<Item>, BridgeError> {
    if !load(loader).await? {
        return Ok(None);
    }
    Ok(item_from(bridge::bank::get_item(loader, query.selector())?))
}

pub(crate) async fn open(loader: &impl Loader) -> Result<bool, BridgeError> {
    if !load(loader).await? || !bridge::bank::open(loader)? {
        return Ok(false);
    }
    arrive(loader, OPEN_TIMEOUT, |_| {
        Ok(bridge::bank::is_open(loader)?.then_some(true))
    })
    .await
}

fn matches_stack(item: &Item, item_id: Option<i32>, char_item_id: Option<i64>) -> bool {
    item_id == Some(item.item_id) && char_item_id.is_none_or(|id| item.char_item_id == Some(id))
}

pub(crate) async fn deposit(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let held = match inventory::item(loader, query)? {
        Some(item) => Some(item),
        None => house::item(loader, query)?,
    };
    let Some(stored) = held else {
        return Ok(false);
    };
    let replies = Packets::<BankFromInvPacket>::subscribe(subscribe);
    if !bridge::bank::deposit(loader, by_id(stored.item_id))? {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        matches_stack(&stored, packet.item_id, packet.char_item_id).then_some(packet.success)
    })
    .await)
}

pub(crate) async fn withdraw(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
) -> Result<bool, BridgeError> {
    let banked = match item(loader, query).await {
        Ok(Some(banked)) => banked,
        Ok(None) | Err(BridgeError::BankUnavailable(_)) => return Ok(false),
        Err(error) => return Err(error),
    };
    let replies = Packets::<BankToInvPacket>::subscribe(subscribe);
    if !bridge::bank::withdraw(loader, by_id(banked.item_id))? {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        matches_stack(&banked, packet.item_id, packet.char_item_id)
            .then_some(packet.success.unwrap_or(true))
    })
    .await)
}

pub(crate) async fn swap(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    inventory_query: &ItemQuery,
    bank_query: &ItemQuery,
) -> Result<bool, BridgeError> {
    let Some(banked) = item(loader, bank_query).await? else {
        return Ok(false);
    };
    let Some(stored) = inventory::item(loader, inventory_query)? else {
        return Ok(false);
    };
    let replies = Packets::<BankSwapInvPacket>::subscribe(subscribe);
    if !bridge::bank::swap(loader, by_id(stored.item_id), by_id(banked.item_id))? {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        let outgoing = matches_stack(
            &stored,
            packet.inventory_item_id,
            packet.inventory_char_item_id,
        );
        let incoming = matches_stack(&banked, packet.bank_item_id, packet.bank_char_item_id);
        (outgoing && incoming).then_some(packet.success.unwrap_or(true))
    })
    .await)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use mira_protocol::{
        CharItemId,
        state::inventory::{Inventory, Place},
    };
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet, readiness, selects, value},
    };

    fn row(id: f64, name: &str) -> Value {
        value(json!({ "itemId": id, "charItemId": id * 10.0, "name": name, "quantity": 1 }))
    }

    fn account(
        bag: Vec<(f64, &'static str)>,
        house: Vec<(f64, &'static str)>,
        bank: Vec<(f64, &'static str)>,
        mut replies: Vec<serde_json::Value>,
    ) -> (FakeLoader, Rc<Events>) {
        let events = Rc::new(Events::default());
        let mut loaded = false;
        let publisher = events.clone();
        let loader = FakeLoader::new(move |callback, args| {
            let find = |items: &[(f64, &str)], selector: &Value| {
                items
                    .iter()
                    .find(|(id, name)| selects(selector, *id, name))
                    .map_or(Value::Null, |(id, name)| row(*id, name))
            };
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "bank.isLoaded" => Value::Bool(loaded),
                "bank.loadItems" => {
                    loaded = true;
                    Value::Null
                }
                "bank.getItems" => {
                    Value::List(bank.iter().map(|(id, name)| row(*id, name)).collect())
                }
                "bank.getItem" => find(&bank, &args[0]),
                "inventory.getItem" => find(&bag, &args[0]),
                "house.getItem" => find(&house, &args[0]),
                "bank.deposit" | "bank.withdraw" | "bank.swap" => {
                    for reply in std::mem::take(&mut replies) {
                        publisher.publish(&packet(reply));
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, events)
    }

    fn by_name(name: &str) -> ItemQuery {
        ItemQuery::Name(name.into())
    }

    #[tokio::test(start_paused = true)]
    async fn reads_load_the_bank_once() {
        let (loader, _) = account(
            Vec::new(),
            Vec::new(),
            vec![(1.0, "Gem"), (2.0, "Ore")],
            Vec::new(),
        );
        let names: Vec<_> = items(&loader)
            .await
            .unwrap()
            .into_iter()
            .map(|item| serde_json::to_value(item).unwrap()["name"].clone())
            .collect();
        assert_eq!(names, [json!("Gem"), json!("Ore")]);
        assert!(item(&loader, &by_name("ore")).await.unwrap().is_some());
        assert_eq!(item(&loader, &by_name("Sword")).await, Ok(None));
        assert_eq!(loader.count("bank.loadItems"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn depositing_finishes_on_the_servers_answer_for_that_item() {
        let other = json!({ "cmd": "bankFromInv", "ItemID": 9, "bSuccess": 1 });
        for (answer, expected) in [(1, true), (0, false)] {
            let another_stack =
                json!({ "cmd": "bankFromInv", "ItemID": 5, "CharItemID": 51, "bSuccess": 1 });
            let ours = json!({ "cmd": "bankFromInv", "ItemID": 5, "bSuccess": answer, "msg": "" });
            let (loader, events) = account(
                vec![(5.0, "Gem")],
                Vec::new(),
                Vec::new(),
                vec![other.clone(), another_stack, ours],
            );
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                deposit(&loader, subscribe, &by_name("Gem")).await,
                Ok(expected),
                "bSuccess {answer}"
            );
        }

        let (loader, events) = account(vec![(5.0, "Gem")], Vec::new(), Vec::new(), vec![other]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            deposit(&loader, subscribe, &by_name("Gem")).await,
            Ok(false)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn depositing_takes_from_the_house_what_the_bag_lacks() {
        let banked = json!({ "cmd": "bankFromInv", "ItemID": 7, "bSuccess": 1 });
        let (loader, events) = account(Vec::new(), vec![(7.0, "Toy")], Vec::new(), vec![banked]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(deposit(&loader, subscribe, &by_name("Toy")).await, Ok(true));

        let (loader, events) = account(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            deposit(&loader, subscribe, &by_name("Toy")).await,
            Ok(false)
        );
        assert_eq!(loader.count("bank.deposit"), 0);
    }

    async fn check_transfer(reply: serde_json::Value, expected: Option<bool>) {
        let cmd = reply["cmd"].as_str().unwrap();
        let mut state = Inventory::default();
        state.apply(
            "loadInventoryBig",
            &json!({"items":[
                {"ItemID":5,"CharItemID":"50","sName":"Gem","iQty":1}
            ]}),
        );
        state.load_bank(&[json!({"ItemID":"6","CharItemID":60,"sName":"Ore","iQty":1})]);
        state.apply(cmd, &reply);
        let moved = expected == Some(true);
        let bag = state.get(Place::Bag).unwrap();
        let bank = state.get(Place::Bank).unwrap();
        let swapped = moved && cmd == "bankSwapInv";
        assert_eq!(bag.by_char_id(CharItemId(60)).is_some(), moved, "{reply}");
        assert_eq!(bank.by_char_id(CharItemId(60)).is_none(), moved, "{reply}");
        assert_eq!(bag.by_char_id(CharItemId(50)).is_none(), swapped, "{reply}");
        assert_eq!(
            bank.by_char_id(CharItemId(50)).is_some(),
            swapped,
            "{reply}"
        );

        let (loader, events) = account(
            vec![(5.0, "Gem")],
            Vec::new(),
            vec![(6.0, "Ore")],
            vec![reply.clone()],
        );
        let subscribe = |wants| events.subscribe(wants);
        let started = tokio::time::Instant::now();
        let result = match cmd {
            "bankToInv" => withdraw(&loader, subscribe, &by_name("Ore")).await,
            "bankSwapInv" => swap(&loader, subscribe, &by_name("Gem"), &by_name("Ore")).await,
            _ => unreachable!(),
        };
        assert_eq!(result, Ok(moved), "{reply}");
        assert_eq!(started.elapsed().is_zero(), expected.is_some(), "{reply}");
    }

    #[tokio::test(start_paused = true)]
    async fn withdrawals_and_swaps_agree_with_the_inventory_reducer() {
        for moved in [
            json!({"cmd":"bankToInv","ItemID":"6"}),
            json!({"cmd":"bankToInv","ItemID":6,"CharItemID":60,"success":"True"}),
            json!({"cmd":"bankSwapInv","invItemID":"5","bankItemID":6}),
            json!({
                "cmd":"bankSwapInv","invItemID":5,"invCharItemID":"50",
                "bankItemID":"6","bankCharItemID":60,"bitSuccess":"1"
            }),
        ] {
            check_transfer(moved, Some(true)).await;
        }
        for rejected in [
            json!({"cmd":"bankToInv","ItemID":6,"CharItemID":"60","bSuccess":0}),
            json!({"cmd":"bankToInv","ItemID":6,"bitSuccess":"0"}),
            json!({"cmd":"bankSwapInv","invItemID":5,"bankItemID":6,"bSuccess":"0"}),
            json!({"cmd":"bankSwapInv","invItemID":5,"bankItemID":6,"bSuccess":1,"success":false}),
        ] {
            check_transfer(rejected, Some(false)).await;
        }
        for unrelated in [
            json!({"cmd":"bankToInv","ItemID":6,"CharItemID":"61","bSuccess":1}),
            json!({
                "cmd":"bankSwapInv","invItemID":5,"invCharItemID":51,
                "bankItemID":6,"bankCharItemID":"60"
            }),
            json!({
                "cmd":"bankSwapInv","invItemID":5,"invCharItemID":50,
                "bankItemID":6,"bankCharItemID":"61","bSuccess":0
            }),
        ] {
            check_transfer(unrelated, None).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn withdrawing_finishes_when_the_server_moves_that_item() {
        let moved = |id: u32| json!({ "cmd": "bankToInv", "ItemID": id.to_string() });
        let (loader, events) = account(
            Vec::new(),
            Vec::new(),
            vec![(5.0, "Gem")],
            vec![moved(9), moved(5)],
        );
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            withdraw(&loader, subscribe, &by_name("Gem")).await,
            Ok(true)
        );

        let (loader, events) = account(Vec::new(), Vec::new(), vec![(5.0, "Gem")], vec![moved(9)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            withdraw(&loader, subscribe, &by_name("Gem")).await,
            Ok(false)
        );

        let (loader, events) = account(Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            withdraw(&loader, subscribe, &by_name("Gem")).await,
            Ok(false)
        );
        assert_eq!(loader.count("bank.withdraw"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn swapping_finishes_when_the_server_trades_both_items() {
        let swapped = |inv: u32, bank: u32| json!({ "cmd": "bankSwapInv", "invItemID": inv, "bankItemID": bank.to_string() });
        let (loader, events) = account(
            vec![(5.0, "Gem")],
            Vec::new(),
            vec![(6.0, "Ore")],
            vec![swapped(6, 5), swapped(5, 6)],
        );
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            swap(&loader, subscribe, &by_name("Gem"), &by_name("Ore")).await,
            Ok(true)
        );

        let (loader, events) = account(
            vec![(5.0, "Gem")],
            Vec::new(),
            vec![(6.0, "Ore")],
            vec![swapped(6, 5)],
        );
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            swap(&loader, subscribe, &by_name("Gem"), &by_name("Ore")).await,
            Ok(false)
        );
    }
}
