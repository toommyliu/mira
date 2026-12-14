use serde::Serialize;

use super::{
    bank,
    inventory::{ItemQuery, Row, row},
};
use crate::bridge::{self, CallError, Event, Loader, Subscription};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Ensured {
    Held,
    Missing,
    Stuck,
}

enum Found {
    InReach,
    Banked(i32),
    Missing(Option<Held>),
}

fn locate(
    loader: &impl Loader,
    query: &ItemQuery,
    wanted: i32,
    for_farm: bool,
) -> Result<Option<Found>, CallError> {
    let Some(row) = row(bridge::items::locate(loader, query.selector(), for_farm)?) else {
        return Ok(Some(Found::Missing(None)));
    };
    let count = |key: &str| row.integer::<i32>(key).unwrap_or(0);
    let inventory = count("inventory");
    let house = count("house");
    if count("temp").max(inventory).max(house) >= wanted {
        return Ok(Some(Found::InReach));
    }
    if inventory <= 0 && house <= 0 {
        match row.integer::<i32>("bank") {
            Some(0) => {}
            Some(qty) if qty > 0 => return Ok(Some(Found::Banked(qty))),
            _ => return Ok(None),
        }
    }
    Ok(Some(Found::Missing(Held::from_row(&row))))
}

async fn find(
    loader: &impl Loader,
    query: &ItemQuery,
    wanted: i32,
    for_farm: bool,
) -> Result<Found, CallError> {
    if let Some(found) = locate(loader, query, wanted, for_farm)? {
        return Ok(found);
    }
    if !bank::load(loader).await? {
        return Ok(Found::Missing(None));
    }
    Ok(locate(loader, query, wanted, for_farm)?.unwrap_or(Found::Missing(None)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) item_id: Option<i32>,
    pub(crate) quantity: i32,
    pub(crate) max_stack: Option<i32>,
}

impl Held {
    fn from_row(row: &Row) -> Option<Self> {
        Some(Self {
            item_id: row.positive("itemId"),
            quantity: row.integer("quantity")?,
            max_stack: row.positive("maxStack"),
        })
    }
}

pub(crate) fn held(loader: &impl Loader, query: &ItemQuery) -> Result<Option<Held>, CallError> {
    Ok(row(bridge::items::held(loader, query.selector())?)
        .as_ref()
        .and_then(Held::from_row))
}

pub(crate) async fn contains(
    loader: &impl Loader,
    query: &ItemQuery,
    wanted: i32,
) -> Result<bool, CallError> {
    Ok(match find(loader, query, wanted, false).await? {
        Found::InReach => true,
        Found::Banked(banked) => banked >= wanted,
        Found::Missing(_) => false,
    })
}

pub(crate) async fn ensure(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    wanted: i32,
) -> Result<Ensured, CallError> {
    Ok(ensure_stack(loader, subscribe, query, wanted, false)
        .await?
        .0)
}

pub(crate) async fn ensure_for_farm(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    wanted: i32,
) -> Result<(Ensured, Option<Held>), CallError> {
    ensure_stack(loader, subscribe, query, wanted, true).await
}

async fn ensure_stack(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    wanted: i32,
    for_farm: bool,
) -> Result<(Ensured, Option<Held>), CallError> {
    let mut found = find(loader, query, wanted, for_farm).await?;
    if matches!(found, Found::Banked(_)) {
        if !bank::withdraw(loader, subscribe, query).await? {
            return Ok((Ensured::Stuck, None));
        }
        found = locate(loader, query, wanted, for_farm)?.unwrap_or(Found::Missing(None));
    }
    Ok(match found {
        Found::InReach => (Ensured::Held, None),
        Found::Missing(held) => (Ensured::Missing, held),
        Found::Banked(_) => (Ensured::Stuck, None),
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::{
            inventory::{self, AddItemsPacket},
            testing::{FakeLoader, readiness, value},
        },
    };

    #[tokio::test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    async fn inventory_queries_preserve_stack_order_class_points_and_bank_scope() {
        let (_player, loader) =
            bridge::tests::as3_fixture("as3/tests/reads", "target/inventory.swf");
        let set = |world| loader.call("setWorld", vec![value(world)]).unwrap();
        set(json!({"invTree":{"7":{"sName":"Gem","bTemp":0,"iQty":18}}}));
        let update = |body: serde_json::Value| {
            let raw = json!({"type":"json","dataObj":body}).to_string();
            let cmd = value(body["cmd"].clone());
            let resolved = loader
                .call("inventory.resolveItemUpdate", vec![value(body)])
                .unwrap();
            let event = Event::parse(
                "onExtensionResponse",
                &[Value::List(vec![
                    "json".into(),
                    cmd,
                    Value::String(raw.clone()),
                    resolved,
                ])],
            )
            .unwrap()
            .unwrap();
            let Event::ExtensionResponse { packet } = event else {
                unreachable!()
            };
            assert_eq!(packet.text(), raw);
            packet
        };
        let packet = update(json!({"cmd":"addItems","items":{"7":{"iQty":2}}}));
        let added = packet.read::<AddItemsPacket>().unwrap();
        assert_eq!(added.items[0].name, "Gem");
        assert_eq!(added.items[0].quantity, Some(2));
        assert!(!added.items[0].temp);
        let packet = update(json!({"cmd":"getDrop","ItemID":"7","bSuccess":1}));
        let pickup = packet
            .read::<crate::domain::drops::GetDropPacket>()
            .unwrap();
        assert_eq!(pickup.item_id, Some(7));
        assert_eq!(pickup.name, "Gem");
        assert!(pickup.success);

        set(json!({}));
        assert_eq!(inventory::quantity(&loader, &gem()), Ok(0));
        assert_eq!(inventory::temp_quantity(&loader, &gem()), Ok(0));
        assert_eq!(inventory::equipped(&loader, &gem()), Ok(false));
        assert_eq!(held(&loader, &gem()), Ok(None));

        set(json!({
            "myAvatar": {
                "objData": {}, "dataLeaf": {}, "bank": [],
                "tempitems": [{"ItemID":"7", "sName":"Gem", "iQty":"2", "iStk":"5"}],
                "items": [
                    {"ItemID":8, "sName":"Gem", "sType":"Class", "iQty":5000, "iStk":1, "bEquip":1},
                    {"ItemID":9, "sName":"Gem", "iQty":4, "iStk":10}
                ],
                "houseitems": [{"ItemID":10, "sName":"Gem", "iQty":6, "iStk":20}]
            },
            "bankinfo":{"BankArray":[{"ItemID":11, "sName":"Gem", "iQty":12, "iStk":30}]}
        }));
        assert_eq!(inventory::quantity(&loader, &gem()), Ok(5000));
        assert_eq!(inventory::temp_quantity(&loader, &gem()), Ok(2));
        assert_eq!(inventory::equipped(&loader, &gem()), Ok(true));
        assert_eq!(
            inventory::quantity(&loader, &ItemQuery::ItemId { item_id: 9 }),
            Ok(4)
        );
        let count = |item_id| {
            held(&loader, &ItemQuery::ItemId { item_id })
                .unwrap()
                .unwrap()
                .quantity
        };
        assert_eq!(
            [count(7), count(8), count(9), count(10), count(11)],
            [2, 1, 4, 6, 0]
        );
        assert_eq!(contains(&loader, &gem(), 6).await, Ok(true));
        assert_eq!(contains(&loader, &gem(), 7).await, Ok(false));
        assert_eq!(
            contains(&loader, &ItemQuery::ItemId { item_id: 11 }, 12).await,
            Ok(true)
        );
        let expected = Held {
            item_id: Some(7),
            quantity: 2,
            max_stack: Some(5),
        };
        assert_eq!(held(&loader, &gem()), Ok(Some(expected)));
        assert_eq!(
            ensure_for_farm(&loader, |_| unreachable!(), &gem(), 7).await,
            Ok((Ensured::Missing, Some(expected)))
        );
    }

    #[derive(Default)]
    struct Account {
        temp: i32,
        inventory: i32,
        house: i32,
        bank: i32,
        bank_loaded: bool,
        spent_on_withdrawal: i32,
        full: bool,
        out_of_game: bool,
    }

    fn game(account: Account) -> (FakeLoader, Rc<Events>, Rc<RefCell<Account>>) {
        let events = Rc::new(Events::default());
        let account = Rc::new(RefCell::new(account));
        let (publisher, state) = (events.clone(), account.clone());
        let loader = FakeLoader::new(move |callback, args| {
            let mut account = state.borrow_mut();
            Ok(match callback {
                "items.locate" if account.out_of_game => Value::Null,
                "items.locate" => value(json!({
                    "temp": account.temp,
                    "inventory": account.inventory,
                    "house": account.house,
                    "bank": if account.bank_loaded { account.bank } else { -1 },
                    "itemId": (args[1] == Value::Bool(true) && account.inventory > 0).then_some(5),
                    "quantity": (args[1] == Value::Bool(true)).then_some(account.inventory),
                })),
                "player.getReadiness" => readiness(true, true, true),
                "bank.isLoaded" => Value::Bool(account.bank_loaded),
                "bank.loadItems" => {
                    account.bank_loaded = true;
                    Value::Null
                }
                "bank.getItem" if account.bank > 0 => {
                    value(json!({ "itemId": 5, "quantity": account.bank }))
                }
                "bank.getItem" => Value::Null,
                "bank.withdraw" if account.full => Value::Bool(false),
                "bank.withdraw" => {
                    account.inventory =
                        std::mem::take(&mut account.bank) - account.spent_on_withdrawal;
                    publisher.publish(&Event::ExtensionResponse {
                        packet: json!({
                            "type": "json",
                            "dataObj": { "cmd": "bankToInv", "ItemID": "5" },
                        })
                        .to_string()
                        .into(),
                    });
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other}"),
            })
        });
        (loader, events, account)
    }

    fn gem() -> ItemQuery {
        ItemQuery::Name("Gem".into())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stack_outside_the_bank_answers_in_one_game_call() {
        let holding = |temp, inventory, house| Account {
            temp,
            inventory,
            house,
            ..Account::default()
        };
        for (account, wanted, held) in [
            (holding(5, 0, 0), 5, true),
            (holding(0, 5, 0), 5, true),
            (holding(0, 0, 2), 2, true),
            (holding(0, 3, 0), 5, false),
            (holding(0, 0, 1), 2, false),
            (
                Account {
                    bank_loaded: true,
                    ..Account::default()
                },
                1,
                false,
            ),
            (
                Account {
                    inventory: 9,
                    out_of_game: true,
                    ..Account::default()
                },
                1,
                false,
            ),
        ] {
            let (loader, events, _) = game(account);
            let subscribe = |wants| events.subscribe(wants);
            let expected = if held {
                Ensured::Held
            } else {
                Ensured::Missing
            };
            assert_eq!(contains(&loader, &gem(), wanted).await, Ok(held));
            assert_eq!(
                ensure(&loader, subscribe, &gem(), wanted).await,
                Ok(expected)
            );
            assert_eq!(loader.count("items.locate"), 2);
            assert_eq!(loader.total_calls(), 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_bank_loads_once_when_nothing_else_has_the_item() {
        let (loader, _, _) = game(Account {
            bank: 4,
            ..Account::default()
        });
        assert_eq!(contains(&loader, &gem(), 4).await, Ok(true));
        assert_eq!(contains(&loader, &gem(), 5).await, Ok(false));
        assert_eq!(loader.count("bank.loadItems"), 1);
        assert_eq!(loader.count("bank.withdraw"), 0);

        let before = loader.total_calls();
        assert_eq!(contains(&loader, &gem(), 1).await, Ok(true));
        assert_eq!(loader.total_calls() - before, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn farming_uses_the_latest_lookup_including_any_change_during_withdrawal() {
        for (inventory, bank, spent_on_withdrawal, calls) in [(2, 0, 0, 1), (0, 5, 3, 2)] {
            let (loader, events, _) = game(Account {
                inventory,
                bank,
                spent_on_withdrawal,
                bank_loaded: true,
                ..Account::default()
            });
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                ensure_for_farm(&loader, subscribe, &gem(), 5).await,
                Ok((
                    Ensured::Missing,
                    Some(Held {
                        item_id: Some(5),
                        quantity: 2,
                        max_stack: None
                    })
                ))
            );
            assert_eq!(loader.count("items.locate"), calls);
            assert_eq!(loader.count("items.held"), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn ensure_withdraws_a_banked_stack_even_when_it_is_short() {
        for (wanted, expected) in [(4, Ensured::Held), (5, Ensured::Missing)] {
            let (loader, events, account) = game(Account {
                bank: 4,
                bank_loaded: true,
                ..Account::default()
            });
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                ensure(&loader, subscribe, &gem(), wanted).await,
                Ok(expected),
                "{wanted}"
            );
            assert_eq!(account.borrow().inventory, 4);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stack_with_no_room_to_leave_the_bank_is_stuck() {
        let (loader, events, account) = game(Account {
            bank: 4,
            bank_loaded: true,
            full: true,
            ..Account::default()
        });
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            ensure(&loader, subscribe, &gem(), 1).await,
            Ok(Ensured::Stuck)
        );
        assert_eq!(account.borrow().bank, 4);
    }
}
