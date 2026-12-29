use serde::Serialize;

use super::{
    arguments::Wanted,
    bank,
    inventory::{ItemQuery, row},
};
use crate::bridge::{self, BridgeError, Event, Loader, Subscription};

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
    Missing,
}

struct Stacks {
    temp: i32,
    inventory: i32,
    house: i32,
    bank: Option<i32>,
}

fn locate(loader: &impl Loader, query: &ItemQuery) -> Result<Option<Stacks>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            let inv = &w.inventory;
            Some(Stacks {
                temp: query.temp(&inv.temp).map_or(0, |i| i.quantity),
                inventory: query.quantity(&inv.items),
                house: query.quantity(&inv.house),
                bank: inv.bank_loaded.then(|| query.quantity(&inv.bank)),
            })
        }));
    }

    Ok(
        row(bridge::items::locate(loader, query.selector())?).map(|row| {
            let count = |key: &str| row.integer(key).unwrap_or(0);
            Stacks {
                temp: count("temp"),
                inventory: count("inventory"),
                house: count("house"),
                bank: row.integer("bank").filter(|quantity| *quantity >= 0),
            }
        }),
    )
}

impl Stacks {
    fn found(&self, needed: i32) -> Option<Found> {
        if self.temp.max(self.inventory).max(self.house) >= needed {
            return Some(Found::InReach);
        }
        if self.inventory > 0 || self.house > 0 {
            return Some(Found::Missing);
        }
        self.bank.map(|banked| {
            if banked > 0 {
                Found::Banked(banked)
            } else {
                Found::Missing
            }
        })
    }
}

async fn find(loader: &impl Loader, query: &ItemQuery, needed: i32) -> Result<Found, BridgeError> {
    let look = || -> Result<Option<Found>, BridgeError> {
        Ok(match locate(loader, query)? {
            Some(stacks) => stacks.found(needed),
            None => Some(Found::Missing),
        })
    };
    if let Some(found) = look()? {
        return Ok(found);
    }
    if !bank::load(loader).await? {
        return Ok(Found::Missing);
    }
    Ok(look()?.unwrap_or(Found::Missing))
}

pub(crate) struct Held {
    pub(crate) item_id: Option<i32>,
    pub(crate) quantity: i32,
    pub(crate) max_stack: Option<i32>,
}

pub(crate) fn held(loader: &impl Loader, query: &ItemQuery) -> Result<Option<Held>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            let inv = &w.inventory;
            let (item_id, quantity, max) = if let Some(i) = query.temp(&inv.temp) {
                (i.item_id, i.quantity, i.max_stack)
            } else {
                let i = query.find(&inv.items).or_else(|| query.find(&inv.house))?;
                (i.item_id, i.quantity, i.max_stack)
            };
            Some(Held {
                item_id: Some(item_id),
                quantity,
                max_stack: (max > 0).then_some(max),
            })
        }));
    }

    Ok(
        row(bridge::items::held(loader, query.selector())?).map(|row| Held {
            item_id: row.positive("itemId"),
            quantity: row.integer("quantity").unwrap_or(0),
            max_stack: row.positive("maxStack"),
        }),
    )
}

pub(crate) async fn contains(
    loader: &impl Loader,
    query: &ItemQuery,
    wanted: Wanted,
) -> Result<bool, BridgeError> {
    let Some(needed) = wanted.needed() else {
        return Ok(true);
    };
    Ok(match find(loader, query, needed).await? {
        Found::InReach => true,
        Found::Banked(banked) => banked >= needed,
        Found::Missing => false,
    })
}

pub(crate) async fn ensure(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    wanted: Wanted,
) -> Result<Ensured, BridgeError> {
    let Some(needed) = wanted.needed() else {
        return Ok(Ensured::Held);
    };
    let banked = match find(loader, query, needed).await? {
        Found::InReach => return Ok(Ensured::Held),
        Found::Missing => return Ok(Ensured::Missing),
        Found::Banked(banked) => banked,
    };
    if !bank::withdraw(loader, subscribe, query).await? {
        return Ok(Ensured::Stuck);
    }
    Ok(if banked >= needed {
        Ensured::Held
    } else {
        Ensured::Missing
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet, readiness, value},
    };

    #[derive(Default)]
    struct Account {
        temp: i32,
        inventory: i32,
        house: i32,
        bank: i32,
        bank_loaded: bool,
        full: bool,
        out_of_game: bool,
    }

    fn game(account: Account) -> (FakeLoader, Rc<Events>, Rc<RefCell<Account>>) {
        let events = Rc::new(Events::default());
        let account = Rc::new(RefCell::new(account));
        let (publisher, state) = (events.clone(), account.clone());
        let loader = FakeLoader::new(move |callback, _| {
            let mut account = state.borrow_mut();
            Ok(match callback {
                "items.locate" if account.out_of_game => Value::Null,
                "items.locate" => value(json!({
                    "temp": account.temp,
                    "inventory": account.inventory,
                    "house": account.house,
                    "bank": if account.bank_loaded { account.bank } else { -1 },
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
                    account.inventory = std::mem::take(&mut account.bank);
                    publisher.publish(&packet(json!({ "cmd": "bankToInv", "ItemID": "5" })));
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
            assert_eq!(contains(&loader, &gem(), wanted.into()).await, Ok(held));
            assert_eq!(
                ensure(&loader, subscribe, &gem(), wanted.into()).await,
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
        assert_eq!(contains(&loader, &gem(), 4.into()).await, Ok(true));
        assert_eq!(contains(&loader, &gem(), 5.into()).await, Ok(false));
        assert_eq!(loader.count("bank.loadItems"), 1);
        assert_eq!(loader.count("bank.withdraw"), 0);

        let before = loader.total_calls();
        assert_eq!(contains(&loader, &gem(), 1.into()).await, Ok(true));
        assert_eq!(loader.total_calls() - before, 1);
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
                ensure(&loader, subscribe, &gem(), wanted.into()).await,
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
            ensure(&loader, subscribe, &gem(), 1.into()).await,
            Ok(Ensured::Stuck)
        );
        assert_eq!(account.borrow().bank, 4);
    }
}
