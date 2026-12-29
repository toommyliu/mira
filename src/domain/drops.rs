use serde::Deserialize;

use super::{
    arguments::Wanted,
    inventory::{AddedItem, Item, ItemQuery, added_items, item_from, reply, rows},
    wait_until_ready,
};
use crate::bridge::{
    self, BridgeError, Event, Format, Loader, Packet, Packets, Subscription, packets::wire,
};

#[expect(clippy::disallowed_methods, reason = "lists all pending drops")]
pub(crate) fn items(loader: &impl Loader) -> Result<Vec<Item>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| w.inventory.drops.clone()));
    }

    Ok(rows(bridge::drops::get_items(loader)?, item_from))
}

pub(crate) fn item(loader: &impl Loader, query: &ItemQuery) -> Result<Option<Item>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| query.find(&w.inventory.drops).cloned()));
    }

    Ok(item_from(bridge::drops::get_item(
        loader,
        query.selector(),
    )?))
}

pub(crate) fn contains(
    loader: &impl Loader,
    query: Option<&ItemQuery>,
    wanted: Wanted,
) -> Result<bool, BridgeError> {
    let Some(needed) = wanted.needed() else {
        return Ok(true);
    };
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            w.inventory.drops.iter().any(|i| {
                i.quantity >= needed && query.is_none_or(|q| q.picks(Some(i.item_id), &i.name))
            })
        }));
    }
    bridge::drops::contains(
        loader,
        query.map_or(bridge::Value::Null, ItemQuery::selector),
        needed,
    )
}

pub(crate) fn reject(loader: &impl Loader, query: &ItemQuery) -> Result<bool, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.act(|c| {
            let drops = &mut c.world.inventory.drops;
            let i = drops
                .iter()
                .position(|i| query.picks(Some(i.item_id), &i.name))
                .ok_or(mira_protocol::Error::Action)?;
            drops.remove(i);
            Ok(())
        }));
    }

    bridge::drops::reject(loader, query.selector())
}

#[derive(Deserialize)]
pub(crate) struct GetDropPacket {
    #[serde(rename = "ItemID", default, deserialize_with = "wire::integer")]
    pub(crate) item_id: Option<i32>,
    #[serde(rename = "bSuccess", default, deserialize_with = "wire::flag")]
    pub(crate) success: bool,
}

impl Packet for GetDropPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "getDrop";
}

#[derive(Deserialize)]
pub(crate) struct DropItemPacket {
    #[serde(default, deserialize_with = "added_items")]
    pub(crate) items: Vec<AddedItem>,
}

impl Packet for DropItemPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "dropItem";
}

pub(crate) async fn accept(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let replies = Packets::<GetDropPacket>::subscribe(subscribe);
    let requested = if let Some(s) = loader.session() {
        let Some(id) = s.read(|w| query.find(&w.inventory.drops).map(|i| i.item_id)) else {
            return Ok(false);
        };
        if !s.act(|c| c.room("getDrop", &[&id.to_string()])) {
            return Ok(false);
        }
        id
    } else {
        bridge::drops::accept(loader, query.selector())?
    };
    if requested <= 0 {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        (packet.item_id == Some(requested)).then_some(packet.success)
    })
    .await)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet, readiness},
    };

    fn drop_list(requested: f64, mut replies: Vec<serde_json::Value>) -> (FakeLoader, Rc<Events>) {
        let events = Rc::new(Events::default());
        let publisher = events.clone();
        let loader = FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "drops.accept" => {
                    assert_eq!(args, [by_name("Templar").selector()]);
                    for reply in replies.drain(..) {
                        publisher.publish(&packet(reply));
                    }
                    Value::Number(requested)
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
    async fn accepting_finishes_on_the_servers_answer_for_that_drop() {
        let other = json!({ "cmd": "getDrop", "ItemID": 9, "bSuccess": 1 });
        for (answer, expected) in [(1, true), (0, false)] {
            let ours = json!({ "cmd": "getDrop", "ItemID": "45230", "bSuccess": answer });
            let (loader, events) = drop_list(45230.0, vec![other.clone(), ours]);
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                accept(&loader, subscribe, &by_name("Templar")).await,
                Ok(expected),
                "bSuccess {answer}"
            );
        }

        let (loader, events) = drop_list(45230.0, vec![other]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            accept(&loader, subscribe, &by_name("Templar")).await,
            Ok(false)
        );

        let (loader, events) = drop_list(0.0, Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        let started = tokio::time::Instant::now();
        assert_eq!(
            accept(&loader, subscribe, &by_name("Templar")).await,
            Ok(false)
        );
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    }
}
