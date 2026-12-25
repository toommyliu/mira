use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    calls::CallResult,
    feeds::{Feed, FeedId, Feeds},
};
use crate::{
    bridge::{
        Event, Loader, UnboundedSubscription,
        packets::{Sender, disconnected, raw},
    },
    domain::packets,
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Subscribe {
        id: FeedId,
        from: Option<Sender>,
        cmds: Option<Vec<String>>,
    },
    SendToServer {
        packet: String,
    },
    SendToClient {
        data: serde_json::Map<String, Value>,
    },
}

pub(super) fn serve(
    loader: &impl Loader,
    subscribe: impl FnOnce(Box<dyn Fn(&Event) -> bool>) -> UnboundedSubscription,
    feeds: &Feeds,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Subscribe { id, from, cmds } => reply!((), {
            let unfiltered = from.is_none() && cmds.is_none();
            let events = || subscribe(Box::new(wants(from, cmds)));
            if unfiltered {
                super::events::open_packets(feeds, id, events, read);
            } else {
                feeds.open(
                    id,
                    Feed::new(events(), |event, items| items.extend(read(event))),
                );
            }
        }),
        Request::SendToServer { packet } => reply!(bool, packets::send_to_server(loader, &packet)?),
        Request::SendToClient { data } => reply!(bool, packets::send_to_client(loader, &data)?),
    })
}

fn wants(from: Option<Sender>, cmds: Option<Vec<String>>) -> impl Fn(&Event) -> bool {
    move |event| match event {
        Event::SmartFoxDebug { .. } => raw(event).is_some_and(|packet| {
            packet.from == Sender::Client
                && from != Some(Sender::Server)
                && cmds.as_ref().is_none_or(|cmds| {
                    let cmd = packet
                        .text
                        .split_once("%xt%")
                        .and_then(|(_, body)| body.split('%').nth(1));
                    cmds.iter().any(|wanted| Some(wanted.as_str()) == cmd)
                })
        }),
        Event::ExtensionResponse { packet } => {
            from != Some(Sender::Client)
                && cmds.as_ref().is_none_or(|cmds| {
                    packet
                        .command()
                        .is_some_and(|command| cmds.iter().any(|cmd| cmd == command))
                })
        }
        event => disconnected(event),
    }
}

fn read(event: Event) -> Option<Value> {
    match event {
        Event::SmartFoxDebug { .. } => raw(&event)
            .filter(|packet| packet.from == Sender::Client)
            .map(|packet| json!({ "from": "client", "packet": packet.text })),
        Event::ExtensionResponse { packet } => {
            Some(json!({ "from": "server", "packet": packet.text() }))
        }
        event if disconnected(&event) => Some(json!({ "lost": true })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bridge::{Events, MAILBOX_CAPACITY},
        domain::testing::FakeLoader,
        scripting::feeds::{self, Tab},
    };

    fn subscribe(events: &Events, feeds: &Feeds, id: u64, request: Value) {
        let mut request = request;
        request["op"] = "subscribe".into();
        request["id"] = id.into();
        let request = serde_json::from_value(request).unwrap();
        let loader = FakeLoader::new(|callback, _| panic!("{callback} was called"));
        assert_eq!(
            serve(
                &loader,
                |wants| events.subscribe_unbounded(wants),
                feeds,
                request
            ),
            Ok(Value::Null)
        );
    }

    async fn next(feeds: &Feeds, id: u64) -> Value {
        let request = serde_json::from_value(json!({ "op": "next", "id": id })).unwrap();
        feeds::serve(feeds, request).await.unwrap()
    }

    #[tokio::test]
    async fn a_feed_delivers_the_packets_its_filter_names_in_order() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(
            &events,
            &feeds,
            1,
            json!({ "from": "server", "cmds": ["ct", "respawnMon"] }),
        );
        subscribe(
            &events,
            &feeds,
            2,
            json!({ "from": "client", "cmds": ["afk"] }),
        );
        subscribe(&events, &feeds, 3, json!({}));
        tab.turn();
        let ct = r#"{"type":"json","dataObj":{"cmd":"ct","m":{}}}"#;
        let respawn = r#"{"type":"str","dataObj":["respawnMon","-1","2"]}"#;
        for event in [
            Event::ExtensionResponse {
                packet: r#"{"type":"json","dataObj":{"cmd":"cts"}}"#.into(),
            },
            Event::ExtensionResponse { packet: ct.into() },
            Event::SmartFoxDebug {
                line: "[Sending - STR]: %xt%zm%afk%1%true%, (len: 24)".into(),
            },
            Event::SmartFoxDebug {
                line: "[Sending - STR]: %xt%zm%afkx%1%".into(),
            },
            Event::SmartFoxDebug {
                line: "[Sending]: %other%zm%afk%1%xt%zm%moveToCell%1%".into(),
            },
            Event::SmartFoxDebug {
                line: "[ RECEIVED ]: %xt%afk%-1%, (len: 11)".into(),
            },
            Event::ExtensionResponse {
                packet: respawn.into(),
            },
            Event::Connection {
                status: "OnConnectionLost".into(),
            },
        ] {
            events.publish(&event);
        }
        tab.turn();
        assert_eq!(
            next(&feeds, 1).await,
            json!({ "lagged": false, "items": [
                { "from": "server", "packet": ct },
                { "from": "server", "packet": respawn },
                { "lost": true },
            ] })
        );
        assert_eq!(
            next(&feeds, 2).await,
            json!({ "lagged": false, "items": [
                { "from": "client", "packet": "%xt%zm%afk%1%true%" },
                { "lost": true },
            ] })
        );
        let everything = next(&feeds, 3).await;
        assert_eq!(everything["items"].as_array().unwrap().len(), 7);
    }

    #[tokio::test]
    async fn unfiltered_feeds_share_one_source_only_while_they_are_open() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        let send = |line: &str| {
            events.publish(&Event::SmartFoxDebug {
                line: format!("[Sending]: {line}"),
            })
        };
        subscribe(&events, &feeds, 1, json!({}));
        send("first");
        subscribe(&events, &feeds, 2, json!({}));
        send("second");
        tab.turn();
        assert_eq!(events.subscribers(), 1);
        let first = json!({"from":"client","packet":"first"});
        let second = json!({"from":"client","packet":"second"});
        assert_eq!(next(&feeds, 1).await["items"], json!([first, second]));
        assert_eq!(next(&feeds, 2).await["items"], json!([second]));

        feeds::serve(&feeds, feeds::Request::Close { id: FeedId(1) })
            .await
            .unwrap();
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        tab.turn();
        assert_eq!(next(&feeds, 2).await["items"], json!([{"lost":true}]));
        feeds::serve(&feeds, feeds::Request::Close { id: FeedId(2) })
            .await
            .unwrap();
        tab.turn();
        assert_eq!(events.subscribers(), 0);
    }

    #[tokio::test]
    async fn a_slow_unfiltered_listener_does_not_lag_its_peer() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(&events, &feeds, 1, json!({}));
        subscribe(&events, &feeds, 2, json!({}));
        assert_eq!(events.subscribers(), 1);

        for i in 0..=MAILBOX_CAPACITY + 1 {
            events.publish(&Event::SmartFoxDebug {
                line: format!("[Sending]: {i}"),
            });
            tab.turn();
            assert_eq!(
                next(&feeds, 1).await,
                json!({"lagged": false, "items": [{"from": "client", "packet": i.to_string()}]})
            );
        }
        let last = (MAILBOX_CAPACITY + 1).to_string();
        assert_eq!(
            next(&feeds, 2).await,
            json!({"lagged": true, "items": [{"from": "client", "packet": last}]})
        );
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        tab.turn();
        for id in [1, 2] {
            assert_eq!(
                next(&feeds, id).await,
                json!({"lagged": false, "items": [{"lost": true}]})
            );
        }
    }

    #[tokio::test]
    async fn overflow_keeps_the_disconnect_before_packets_from_the_next_connection() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(&events, &feeds, 1, json!({}));
        subscribe(&events, &feeds, 2, json!({"from": "client"}));
        for disconnect in [MAILBOX_CAPACITY, 0] {
            for i in 0..=MAILBOX_CAPACITY {
                let event = if i == disconnect {
                    Event::Connection {
                        status: "OnConnectionLost".into(),
                    }
                } else {
                    Event::SmartFoxDebug {
                        line: "[Sending]: %xt%zm%afk%1%true%".into(),
                    }
                };
                events.publish(&event);
            }
            events.publish(&Event::SmartFoxDebug {
                line: "[Sending]: %xt%zm%afk%1%false%".into(),
            });
            tab.turn();
            for id in [1, 2] {
                assert_eq!(
                    next(&feeds, id).await,
                    json!({"lagged": true, "items": [
                        {"lost": true},
                        {"from": "client", "packet": "%xt%zm%afk%1%false%"}
                    ]})
                );
            }
        }
    }

    #[tokio::test]
    async fn closing_a_feed_wakes_pending_reads_and_rejects_later_ones() {
        use crate::scripting::OperationError;
        use futures::{StreamExt, stream::FuturesUnordered};
        use std::task::Poll;

        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(&events, &feeds, 1, json!({}));
        tab.turn();
        let request = feeds::Request::Next { id: FeedId(1) };
        let mut pending = FuturesUnordered::new();
        pending.push(feeds::serve(&feeds, request.clone()));
        pending.push(feeds::serve(&feeds, request.clone()));
        assert!(futures::poll!(pending.next()).is_pending());
        let close = serde_json::from_value(json!({ "op": "close", "id": 1 })).unwrap();
        assert_eq!(feeds::serve(&feeds, close).await, Ok(Value::Null));
        tab.turn();
        assert_eq!(events.subscribers(), 0);
        for _ in 0..2 {
            assert_eq!(
                futures::poll!(pending.next()),
                Poll::Ready(Some(Err(OperationError::Closed)))
            );
        }
        assert_eq!(
            feeds::serve(&feeds, request).await,
            Err(OperationError::Closed)
        );
    }
}
