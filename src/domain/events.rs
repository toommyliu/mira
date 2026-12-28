pub(crate) use mira_protocol::packet::combat::{TargetType, targets};
use mira_protocol::packet::world::{DUNGEON_MOVE, dungeon_move};
use serde::{Deserialize, Serialize};

use super::{
    State, auth,
    combat::{CbPacket, CtPacket, UserMessagePacket},
    drops::DropItemPacket,
    inventory::{self, AddItemsPacket, AddedItem, ItemQuery},
    player::MoveToAreaPacket,
    players::{ExitAreaLine, PlayerUpdate, PlayerUpdateLine, PlayerUpdatePacket, Vitals},
    quests::CompleteQuestPacket,
    world::{EventPacket, MonMapId, RespawnMonLine},
};
use crate::bridge::{self, Event, Loader, Response, packets::disconnected};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GameEventKind {
    MonsterDeath,
    ItemDrop,
    Afk,
    Zone,
    MapJoined,
    CellChanged,
    PlayerJoined,
    PlayerLeft,
    Logout,
    PlayerState,
    MonsterRespawn,
    CounterAttackStart,
    CounterAttackStop,
    AuraAdded,
    AuraRemoved,
    Message,
    ItemAdded,
    QuestCompleted,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GameEvent {
    MonsterDeath {
        mon_map_id: MonMapId,
    },
    ItemDrop {
        item_id: i32,
        name: String,
        quantity: i32,
    },
    Afk {
        username: String,
        #[serde(rename = "self")]
        is_self: bool,
        afk: bool,
    },
    Zone {
        zone: String,
    },
    MapJoined {
        map: String,
    },
    CellChanged {
        username: String,
        #[serde(rename = "self")]
        is_self: bool,
        cell: String,
        pad: String,
    },
    PlayerJoined {
        username: String,
        #[serde(rename = "self")]
        is_self: bool,
    },
    PlayerLeft {
        username: String,
        #[serde(rename = "self")]
        is_self: bool,
    },
    Logout,
    PlayerState {
        username: String,
        #[serde(rename = "self")]
        is_self: bool,
        state: State,
    },
    MonsterRespawn {
        mon_map_id: MonMapId,
    },
    CounterAttackStart {
        mon_map_id: MonMapId,
    },
    CounterAttackStop {
        mon_map_id: MonMapId,
    },
    AuraAdded {
        name: String,
        target_type: TargetType,
        target_id: i32,
        #[serde(rename = "self")]
        is_self: bool,
        duration: Option<f64>,
        icon: Option<String>,
    },
    AuraRemoved {
        name: String,
        target_type: TargetType,
        target_id: i32,
        #[serde(rename = "self")]
        is_self: bool,
    },
    Message {
        text: String,
        mon_map_id: Option<MonMapId>,
    },
    ItemAdded {
        item_id: i32,
        name: String,
        quantity: i32,
        temp: bool,
    },
    QuestCompleted {
        quest_id: i32,
        name: String,
    },
}

pub(crate) trait LocalPlayerIdentity {
    fn username<'a>(&'a self, packet: &'a Response) -> Option<&'a str>;
    fn user_id(&self, packet: &Response) -> Option<i32>;

    fn temp_item(&self, _query: &ItemQuery) -> Option<inventory::TempItem> {
        None
    }
    fn item(&self, _query: &ItemQuery) -> Option<inventory::Item> {
        None
    }

    fn is_me(&self, packet: &Response, username: &str) -> bool {
        !username.is_empty()
            && self
                .username(packet)
                .is_some_and(|me| me.eq_ignore_ascii_case(username))
    }
}

pub(crate) struct LoaderIdentity<'a, L>(pub(crate) &'a L);

impl<L: Loader> LocalPlayerIdentity for LoaderIdentity<'_, L> {
    fn temp_item(&self, query: &ItemQuery) -> Option<inventory::TempItem> {
        inventory::temp_item(self.0, query).ok().flatten()
    }

    fn item(&self, query: &ItemQuery) -> Option<inventory::Item> {
        inventory::item(self.0, query).ok().flatten()
    }

    fn username<'a>(&'a self, packet: &'a Response) -> Option<&'a str> {
        packet.username(|| {
            auth::username(self.0).unwrap_or_else(|error| {
                tracing::debug!(%error, "couldn't read the username for an event");
                None
            })
        })
    }

    fn user_id(&self, packet: &Response) -> Option<i32> {
        packet.user_id(|| {
            bridge::player::get_user_id(self.0)
                .inspect_err(
                    |error| tracing::debug!(%error, "couldn't read the user id for an event"),
                )
                .ok()
                .filter(|id| *id != 0)
        })
    }
}

#[derive(Default)]
pub(crate) struct PlayerIdentity<'a> {
    pub(crate) username: Option<&'a str>,
    pub(crate) user_id: Option<i32>,
}

impl LocalPlayerIdentity for PlayerIdentity<'_> {
    fn username<'a>(&'a self, _: &'a Response) -> Option<&'a str> {
        self.username
    }

    fn user_id(&self, _: &Response) -> Option<i32> {
        self.user_id
    }
}

impl GameEventKind {
    pub(crate) fn wants(self, event: &Event) -> bool {
        let Event::ExtensionResponse { packet } = event else {
            return disconnected(event);
        };
        match self {
            GameEventKind::MonsterDeath => packet.may_report_deaths(),
            GameEventKind::AuraAdded | GameEventKind::AuraRemoved => packet.is::<CtPacket>(),
            GameEventKind::ItemDrop => packet.is::<DropItemPacket>(),
            GameEventKind::Afk | GameEventKind::CellChanged => {
                packet.is::<PlayerUpdatePacket>()
                    || packet.is::<PlayerUpdateLine>()
                    || (self == GameEventKind::CellChanged
                        && packet.matches(bridge::Format::Str, DUNGEON_MOVE))
            }
            GameEventKind::PlayerJoined => packet.is::<PlayerUpdatePacket>(),
            GameEventKind::Zone => packet.is::<EventPacket>(),
            GameEventKind::MapJoined => packet.is::<MoveToAreaPacket>(),
            GameEventKind::PlayerLeft => packet.is::<ExitAreaLine>(),
            GameEventKind::Logout
            | GameEventKind::CounterAttackStart
            | GameEventKind::CounterAttackStop => false,
            GameEventKind::PlayerState => {
                packet.is::<CtPacket>()
                    || packet.is::<PlayerUpdatePacket>()
                    || packet.is::<PlayerUpdateLine>()
            }
            GameEventKind::MonsterRespawn => packet.is::<RespawnMonLine>(),
            GameEventKind::Message => packet.is::<CtPacket>() || packet.is::<UserMessagePacket>(),
            GameEventKind::ItemAdded => packet.is::<AddItemsPacket>(),
            GameEventKind::QuestCompleted => packet.is::<CompleteQuestPacket>(),
        }
    }

    pub(crate) fn needs_connection(self) -> bool {
        self != GameEventKind::Logout
    }

    pub(crate) fn read(
        self,
        event: &Event,
        me: &impl LocalPlayerIdentity,
        events: &mut Vec<GameEvent>,
    ) {
        let Event::ExtensionResponse { packet } = event else {
            if self == GameEventKind::Logout && disconnected(event) {
                events.push(GameEvent::Logout);
            }
            return;
        };
        match self {
            GameEventKind::MonsterDeath => {
                events.extend(
                    packet
                        .monster_deaths()
                        .iter()
                        .map(|&mon_map_id| GameEvent::MonsterDeath { mon_map_id }),
                );
            }
            GameEventKind::AuraAdded | GameEventKind::AuraRemoved => {
                let Some(fight) = packet.read::<CtPacket>() else {
                    return;
                };
                let added = self == GameEventKind::AuraAdded;
                for (target_type, target_id, aura) in fight.auras(added) {
                    let is_self =
                        target_type == TargetType::Player && me.user_id(packet) == Some(target_id);
                    let name = aura.name.clone();
                    events.push(if added {
                        GameEvent::AuraAdded {
                            name,
                            target_type,
                            target_id,
                            is_self,
                            duration: aura.duration,
                            icon: aura.icon.clone(),
                        }
                    } else {
                        GameEvent::AuraRemoved {
                            name,
                            target_type,
                            target_id,
                            is_self,
                        }
                    });
                }
            }
            GameEventKind::ItemDrop => {
                if let Some(dropped) = packet.read::<DropItemPacket>() {
                    events.extend(dropped.items.iter().filter_map(|item| {
                        Some(GameEvent::ItemDrop {
                            item_id: item.item_id.filter(|id| *id > 0)?,
                            name: item.name.clone(),
                            quantity: item.quantity.unwrap_or(1),
                        })
                    }));
                }
            }
            GameEventKind::Afk => {
                if let Some(PlayerUpdate {
                    username,
                    afk: Some(afk),
                    ..
                }) = player_update(packet)
                {
                    events.push(GameEvent::Afk {
                        is_self: me.is_me(packet, &username),
                        username,
                        afk,
                    });
                }
            }
            GameEventKind::CellChanged => {
                if let Some(PlayerUpdate {
                    username,
                    cell: Some(cell),
                    pad: Some(pad),
                    ..
                }) = player_update(packet)
                {
                    events.push(GameEvent::CellChanged {
                        is_self: me.is_me(packet, &username),
                        username,
                        cell,
                        pad,
                    });
                } else if packet.matches(bridge::Format::Str, DUNGEON_MOVE)
                    && let Some((cell, pad)) = packet.body().and_then(dungeon_move)
                    && let Some(username) = me.username(packet)
                {
                    events.push(GameEvent::CellChanged {
                        username: username.into(),
                        is_self: true,
                        cell: cell.into(),
                        pad: pad.into(),
                    });
                }
            }
            GameEventKind::PlayerJoined => {
                if let Some(PlayerUpdate {
                    username,
                    joined: true,
                    ..
                }) = player_update(packet)
                {
                    events.push(GameEvent::PlayerJoined {
                        is_self: me.is_me(packet, &username),
                        username,
                    });
                }
            }
            GameEventKind::PlayerLeft => {
                if let Some(left) = packet.read::<ExitAreaLine>() {
                    let username = left.username.clone();
                    events.push(GameEvent::PlayerLeft {
                        is_self: me.is_me(packet, &username),
                        username,
                    });
                }
            }
            GameEventKind::MapJoined => {
                if let Some(joined) = packet.read::<MoveToAreaPacket>()
                    && !joined.map.is_empty()
                {
                    events.push(GameEvent::MapJoined {
                        map: joined.map.clone(),
                    });
                }
            }
            GameEventKind::Logout
            | GameEventKind::CounterAttackStart
            | GameEventKind::CounterAttackStop => {}
            GameEventKind::PlayerState => {
                if let Some(fight) = packet.read::<CtPacket>() {
                    let mut players: Vec<_> = player_states(&fight).collect();
                    players.sort_by_key(|(username, _)| *username);
                    for (username, state) in players {
                        events.push(GameEvent::PlayerState {
                            is_self: me.is_me(packet, username),
                            username: username.clone(),
                            state,
                        });
                    }
                } else if let Some(PlayerUpdate {
                    username, vitals, ..
                }) = player_update(packet)
                    && let Some(state) = vitals.state()
                {
                    events.push(GameEvent::PlayerState {
                        is_self: me.is_me(packet, &username),
                        username,
                        state,
                    });
                }
            }
            GameEventKind::MonsterRespawn => {
                if let Some(respawned) = packet.read::<RespawnMonLine>() {
                    events.extend(
                        respawned
                            .ids
                            .iter()
                            .copied()
                            .map(|mon_map_id| GameEvent::MonsterRespawn { mon_map_id }),
                    );
                }
            }
            GameEventKind::Message => {
                if let Some(fight) = packet.read::<CtPacket>() {
                    events.extend(
                        fight
                            .messages()
                            .map(|(text, mon_map_id)| GameEvent::Message {
                                text: text.to_owned(),
                                mon_map_id,
                            }),
                    );
                } else if let Some(message) = packet.read::<UserMessagePacket>()
                    && !message.text.is_empty()
                {
                    events.push(GameEvent::Message {
                        text: message.text.clone(),
                        mon_map_id: None,
                    });
                }
            }
            GameEventKind::ItemAdded => {
                if let Some(added) = packet.read::<AddItemsPacket>() {
                    events.extend(added.items.iter().filter_map(|item| added_item(item, me)));
                }
            }
            GameEventKind::QuestCompleted => {
                if let Some(completed) = packet.read::<CompleteQuestPacket>()
                    && completed.success
                    && let Some(quest_id) = completed.quest_id
                {
                    events.push(GameEvent::QuestCompleted {
                        quest_id,
                        name: completed.name.clone(),
                    });
                }
            }
            GameEventKind::Zone => {
                if let Some(event) = packet.read::<EventPacket>() {
                    events.push(GameEvent::Zone {
                        zone: event.args.zone_set.clone(),
                    });
                }
            }
        }
    }
}

fn added_item(item: &AddedItem, me: &impl LocalPlayerIdentity) -> Option<GameEvent> {
    let item_id = item.item_id.or(item.key_id).filter(|id| *id > 0)?;
    let query = ItemQuery::ItemId { item_id };
    let mut name = item.name.clone();
    let mut temp = item.temp.unwrap_or(false);
    // Repeat pickups may send just the quantity under the item's map key.
    if (item.temp.is_none() && !item.banked || temp && name.is_empty())
        && let Some(known) = me.temp_item(&query)
    {
        temp = true;
        if name.is_empty() {
            name = known.name;
        }
    }
    if !temp {
        let banked = item.banked && item.category != "Class";
        if name.is_empty() || banked {
            let known = me.item(&query);
            if banked && known.as_ref().is_none_or(|held| held.category != "Class") {
                return None;
            }
            if name.is_empty()
                && let Some(held) = known
            {
                name = held.name().to_owned();
            }
        }
    }
    Some(GameEvent::ItemAdded {
        item_id,
        name,
        quantity: item.quantity.unwrap_or(1),
        temp,
    })
}

pub(crate) fn own_state(event: &Event, me: &impl LocalPlayerIdentity) -> Option<State> {
    own_change(event, me, Vitals::state)
}

pub(super) fn updates_players(event: &Event) -> bool {
    GameEventKind::PlayerState.wants(event)
        || matches!(event, Event::ExtensionResponse { packet } if packet.is::<CbPacket>())
}

pub(super) fn own_change<T>(
    event: &Event,
    me: &impl LocalPlayerIdentity,
    change: impl Fn(Vitals) -> Option<T>,
) -> Option<T> {
    let Event::ExtensionResponse { packet } = event else {
        return None;
    };
    let mine = |username: &str, vitals: Vitals| {
        let value = change(vitals)?;
        me.is_me(packet, username).then_some(value)
    };
    if let Some(fight) = packet.read::<CtPacket>() {
        return fight
            .players
            .iter()
            .find_map(|(name, player)| mine(name, (*player)?));
    }
    if let Some(fight) = packet.read::<CbPacket>() {
        return fight
            .players
            .iter()
            .find_map(|(name, player)| mine(name, (*player)?));
    }
    let update = player_update(packet)?;
    mine(&update.username, update.vitals)
}

fn player_states(fight: &CtPacket) -> impl Iterator<Item = (&String, State)> {
    fight
        .players
        .iter()
        .filter_map(|(username, player)| Some((username, player.as_ref()?.state()?)))
}

fn player_update(packet: &Response) -> Option<PlayerUpdate> {
    packet
        .read::<PlayerUpdatePacket>()
        .map(|packet| PlayerUpdate::from(packet.as_ref()))
        .or_else(|| {
            packet
                .read::<PlayerUpdateLine>()
                .map(|packet| PlayerUpdate::from(packet.as_ref()))
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{BridgeError, Value},
        domain::testing::FakeLoader,
    };

    const PLAYER: PlayerIdentity = PlayerIdentity {
        username: Some("Player1"),
        user_id: Some(28552),
    };

    fn server(packet: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: packet.to_string().into(),
        }
    }

    fn read(kind: GameEventKind, packet: serde_json::Value) -> Vec<GameEvent> {
        let mut events = Vec::new();
        kind.read(&server(packet), &PLAYER, &mut events);
        events
    }

    fn wanted(kind: GameEventKind, packet: serde_json::Value) -> bool {
        kind.wants(&server(packet))
    }

    #[test]
    fn packets_share_successful_identity_reads_until_connection_changes_or_detach() {
        use ruffle_core::external::ExternalInterface;

        let (player, bridge) = crate::session::tests::fixture();
        let events = bridge.subscribe(|event| matches!(event, Event::ExtensionResponse { .. }));
        let packet = || {
            player.lock().unwrap().mutate_with_update_context(|cx| {
                ExternalInterface::call_method(
                    cx,
                    "onExtensionResponse",
                    &[Value::List(vec!["json".into(), "ct".into(), "{}".into()])],
                );
            });
            let Event::ExtensionResponse { packet } =
                events.try_drain().unwrap().events.pop().unwrap()
            else {
                unreachable!()
            };
            packet
        };
        let mut names = ["", "First", "Second", "Third"].into_iter();
        let mut ids = [None, Some(0), Some(1), Some(2), Some(3)].into_iter();
        let loader = FakeLoader::new(move |callback, _| match callback {
            "flash.getGameObjectS" => Ok(Value::String(format!(r#""{}""#, names.next().unwrap()))),
            "player.getUserId" => ids
                .next()
                .unwrap()
                .map(|id| Value::Number(f64::from(id)))
                .ok_or(BridgeError::NotReady(callback)),
            _ => unreachable!(),
        });
        let me = LoaderIdentity(&loader);
        let check = |name, id, calls| {
            let packet = packet();
            assert_eq!(me.username(&packet), name);
            assert_eq!(me.user_id(&packet), id);
            assert_eq!(loader.total_calls(), calls);
        };
        let delayed = packet();
        bridge
            .call("probe.raise", vec!["OnConnectionLost".into()])
            .unwrap();
        assert_eq!(me.username(&delayed), None);
        assert_eq!(me.user_id(&delayed), None);
        assert_eq!(loader.total_calls(), 0);

        let early = packet();
        assert_eq!(me.username(&early), None);
        assert_eq!(me.user_id(&early), None);
        assert_eq!(loader.total_calls(), 2);
        check(Some("First"), None, 4);
        check(Some("First"), Some(1), 5);
        assert_eq!(me.username(&early), Some("First"));
        assert_eq!(me.user_id(&early), Some(1));
        check(Some("First"), Some(1), 5);
        bridge
            .call("probe.raise", vec!["OnConnection".into()])
            .unwrap();
        check(Some("Second"), Some(2), 7);
        let previous = packet();
        bridge.detach();
        assert_eq!(me.username(&previous), Some("Second"));
        assert_eq!(me.user_id(&previous), Some(2));
        check(Some("Third"), Some(3), 9);
    }

    #[test]
    fn player_updates_share_the_username_and_retry_on_the_next_packet() {
        let mut replies = [
            Err(BridgeError::Stopped),
            Ok(Value::from(r#""Player1""#.to_owned())),
            Ok(Value::from(r#""Player2""#.to_owned())),
        ]
        .into_iter();
        let loader = FakeLoader::new(move |callback, _| {
            assert_eq!(callback, "flash.getGameObjectS");
            replies.next().unwrap()
        });
        for is_self in [false, true, false] {
            let event = server(json!({ "type": "json", "dataObj": {
                "cmd": "uotls", "unm": "player1", "o": { "intState": 1, "afk": true }
            } }));
            assert_eq!(own_state(&event, &PLAYER), Some(State::Idle));
            let mut read = Vec::new();
            GameEventKind::Afk.read(&event, &LoaderIdentity(&loader), &mut read);
            assert_eq!(
                read,
                [GameEvent::Afk {
                    username: "player1".into(),
                    is_self,
                    afk: true
                }]
            );
            assert_eq!(
                own_state(&event, &LoaderIdentity(&loader)),
                is_self.then_some(State::Idle)
            );
        }
        assert_eq!(loader.total_calls(), 3);
    }

    #[test]
    fn each_event_type_reads_only_its_own_packet() {
        let ct = json!({ "type": "json", "dataObj": { "cmd": "ct" } });
        let drop = json!({ "type": "json", "dataObj": { "cmd": "dropItem" } });
        let line = json!({ "type": "str", "dataObj": ["uotls", "-1", "player1", "afk:true"] });
        let zone = json!({ "type": "json", "dataObj": { "cmd": "event", "args": {} } });
        assert!(
            wanted(GameEventKind::MonsterDeath, ct.clone())
                && !wanted(GameEventKind::MonsterDeath, drop.clone())
        );
        assert!(
            wanted(GameEventKind::ItemDrop, drop) && !wanted(GameEventKind::ItemDrop, ct.clone())
        );
        assert!(wanted(GameEventKind::Afk, line) && !wanted(GameEventKind::Afk, ct.clone()));
        assert!(wanted(GameEventKind::Zone, zone) && !wanted(GameEventKind::Zone, ct));
        assert!(GameEventKind::Zone.wants(&Event::Connection {
            status: "OnConnectionLost".into()
        }));
    }

    fn read_deaths(subscription: bridge::Subscription) -> Vec<GameEvent> {
        let mut rows = Vec::new();
        for event in subscription.try_drain().unwrap().events {
            GameEventKind::MonsterDeath.read(&event, &PLAYER, &mut rows);
        }
        rows
    }

    #[test]
    fn flash_reports_ct_deaths_even_before_the_room_snapshot_arrives() {
        let session = crate::session::Session::default();
        let updates = session.subscribe(|event| GameEventKind::MonsterDeath.wants(event));
        let packet = json!({ "type": "json", "dataObj": { "cmd": "ct", "a": false, "m": {
            "7": { "intState": 0, "intHP": 0 },
            "2": { "intState": "0" },
            "3": { "intState": 2, "intHP": 50 },
        } } });
        session.publish_for_test(server(packet));
        assert_eq!(
            read_deaths(updates),
            [
                GameEvent::MonsterDeath {
                    mon_map_id: MonMapId(2)
                },
                GameEvent::MonsterDeath {
                    mon_map_id: MonMapId(7)
                },
            ]
        );
    }

    #[test]
    fn monster_deaths_belong_to_the_packet_that_ended_each_life() {
        use crate::{bridge::testing::packet, session::Session};

        let session = Session::default();
        let subscribe = || session.subscribe(|event| GameEventKind::MonsterDeath.wants(event));
        let all = subscribe();
        session.publish_for_test(packet(json!({
            "cmd":"moveToArea","areaId":42,
            "monBranch":[
                {"MonMapID":2,"MonID":5,"intHP":10,"intHPMax":10,"intState":1},
                {"MonMapID":7,"MonID":5,"intHP":0,"intState":0},
                {"MonMapID":11,"MonID":5,"intHP":20,"intState":2}
            ]
        })));
        session.publish_for_test(packet(json!({"cmd":"cb","m":{
            "11":{"intState":0},"2":{"intHP":"0"},"7":{"intHP":0},"99":{"intHP":0}
        }})));
        let later = subscribe();
        for patch in [
            json!({"cmd":"ct","m":{"2":{"intState":0},"7":{"intState":0},"11":{"intHP":0}}}),
            json!(["mtls", 42, "2", "intState:0,intHP:0"]),
            json!(["respawnMon", 42, "2"]),
            json!({"cmd":"mtls","id":"2","o":{"intHP":0}}),
            json!({"cmd":"cb","m":{"2":{"intHP":0}}}),
            json!(["mtls", 42, "2", "intState:1"]),
            json!(["mtls", 42, "2", "intHP:0"]),
            json!({"cmd":"ct","m":{"2":{"intState":0}}}),
        ] {
            session.publish_for_test(packet(patch));
        }
        let death = |id| GameEvent::MonsterDeath {
            mon_map_id: MonMapId(id),
        };
        assert_eq!(read_deaths(all), [death(2), death(11), death(2), death(2)]);
        assert_eq!(read_deaths(later), [death(2), death(2)]);
    }

    #[test]
    fn a_drop_reports_each_item_with_one_when_the_quantity_is_missing() {
        let packet = json!({ "type": "json", "dataObj": { "cmd": "dropItem", "items": {
            "70": { "ItemID": 70, "sName": "Gem", "iQty": 3 },
            "5": { "ItemID": "5", "sName": "Frog Leg" },
            "0": { "ItemID": 0, "sName": "Nothing" },
        } } });
        assert_eq!(
            read(GameEventKind::ItemDrop, packet),
            [
                GameEvent::ItemDrop {
                    item_id: 70,
                    name: "Gem".into(),
                    quantity: 3
                },
                GameEvent::ItemDrop {
                    item_id: 5,
                    name: "Frog Leg".into(),
                    quantity: 1
                },
            ]
        );
    }

    #[test]
    fn afk_changes_name_the_player_and_whether_it_is_you() {
        let json = |name: &str, afk: bool| json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": name, "o": { "afk": afk } } });
        let line = |name: &str, update: &str| json!({ "type": "str", "dataObj": ["uotls", "-1", name, update] });
        let afk = |username: &str, is_self: bool, afk: bool| GameEvent::Afk {
            username: username.into(),
            is_self,
            afk,
        };
        for (packet, expected) in [
            (json("player1", true), afk("player1", true, true)),
            (json("player1", false), afk("player1", true, false)),
            (
                line("player1", "strFrame:r2,afk:true"),
                afk("player1", true, true),
            ),
            (line("player2", "afk:false"), afk("player2", false, false)),
            (json("player2", true), afk("player2", false, true)),
        ] {
            assert_eq!(
                read(GameEventKind::Afk, packet.clone()),
                [expected],
                "{packet}"
            );
        }
        for packet in [
            line("player1", "strFrame:r2"),
            json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": "player1", "o": { "tx": 5 } } }),
        ] {
            assert_eq!(read(GameEventKind::Afk, packet.clone()), [], "{packet}");
        }
    }

    #[test]
    fn players_moving_joining_and_leaving_name_the_player() {
        let jumped = json!({ "type": "str", "dataObj": ["uotls", "-1", "player2", "strFrame:r2,strPad:Right,px:500,py:375,mvts:-1,mvtd:0,tx:0,ty:0,bResting:false"] });
        let walked = json!({ "type": "str", "dataObj": ["uotls", "-1", "player2", "tx:793,ty:353,sp:8,strFrame:r2"] });
        let respawned = json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": "player1", "o": {
            "intHP": 4850, "intState": 1, "strFrame": "Enter", "strPad": "Spawn"
        } } });
        let entered = json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": "player2", "o": {
            "strUsername": "Player2", "entID": 28554, "strFrame": "r2", "strPad": "Right", "intState": 1, "afk": false
        } } });
        let left = json!({ "type": "str", "dataObj": ["exitArea", "-1", "28554", "player2"] });
        let cell = |username: &str, is_self: bool, cell: &str, pad: &str| GameEvent::CellChanged {
            username: username.into(),
            is_self,
            cell: cell.into(),
            pad: pad.into(),
        };
        assert_eq!(
            read(GameEventKind::CellChanged, jumped),
            [cell("player2", false, "r2", "Right")]
        );
        assert_eq!(read(GameEventKind::CellChanged, walked), []);
        let dungeon = |success| {
            json!({
                "type": "str", "dataObj": ["dungeonMTC", "-1", success, "r3,Left"]
            })
        };
        assert!(crate::domain::world::moves(&server(dungeon("true"))));
        assert_eq!(
            read(GameEventKind::CellChanged, dungeon("true")),
            [cell("Player1", true, "r3", "Left")]
        );
        assert_eq!(read(GameEventKind::CellChanged, dungeon("false")), []);
        assert_eq!(
            read(GameEventKind::CellChanged, respawned.clone()),
            [cell("player1", true, "Enter", "Spawn")]
        );
        assert_eq!(read(GameEventKind::PlayerJoined, respawned), []);
        assert_eq!(
            read(GameEventKind::PlayerJoined, entered),
            [GameEvent::PlayerJoined {
                username: "player2".into(),
                is_self: false
            }]
        );
        assert!(wanted(GameEventKind::PlayerLeft, left.clone()));
        assert_eq!(
            read(GameEventKind::PlayerLeft, left),
            [GameEvent::PlayerLeft {
                username: "player2".into(),
                is_self: false
            }]
        );
    }

    #[test]
    fn joining_a_map_reports_its_name() {
        let packet = json!({ "type": "json", "dataObj": {
            "cmd": "moveToArea", "strMapName": "battleon", "areaName": "battleon-1", "areaId": 161642
        } });
        assert!(wanted(GameEventKind::MapJoined, packet.clone()));
        assert_eq!(
            read(GameEventKind::MapJoined, packet),
            [GameEvent::MapJoined {
                map: "battleon".into()
            }]
        );
    }

    #[test]
    fn logging_out_comes_from_the_lost_connection() {
        let lost = Event::Connection {
            status: "OnConnectionLost".into(),
        };
        let mut events = Vec::new();
        GameEventKind::Logout.read(&lost, &PLAYER, &mut events);
        assert_eq!(events, [GameEvent::Logout]);
        assert!(GameEventKind::Logout.wants(&lost) && !GameEventKind::Logout.needs_connection());
        assert!(!wanted(
            GameEventKind::Logout,
            json!({ "type": "json", "dataObj": { "cmd": "ct" } })
        ));
    }

    #[test]
    fn player_states_come_from_fight_updates_and_player_updates() {
        let fight = json!({ "type": "json", "dataObj": { "cmd": "ct", "p": {
            "player2": { "intState": 2 },
            "player1": { "intMP": 63, "intHP": 0, "intState": 0 },
            "player3": { "intHP": 10 },
        } } });
        let update = json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": "player1", "o": { "intState": 1 } } });
        let cb = json!({ "type": "json", "dataObj": { "cmd": "cb", "p": { "player1": { "intState": 1 } } } });
        assert!(!wanted(GameEventKind::PlayerState, cb.clone()));
        assert!(read(GameEventKind::PlayerState, cb).is_empty());
        let state = |username: &str, is_self: bool, state: State| GameEvent::PlayerState {
            username: username.into(),
            is_self,
            state,
        };
        assert!(
            wanted(GameEventKind::PlayerState, fight.clone())
                && wanted(GameEventKind::PlayerState, update.clone())
        );
        assert_eq!(
            read(GameEventKind::PlayerState, fight),
            [
                state("player1", true, State::Dead),
                state("player2", false, State::Combat),
            ]
        );
        assert_eq!(
            read(GameEventKind::PlayerState, update),
            [state("player1", true, State::Idle)]
        );
    }

    #[test]
    fn a_respawn_reports_each_monster() {
        let respawned = |ids: &str| json!({ "type": "str", "dataObj": ["respawnMon", "-1", ids] });
        assert!(wanted(GameEventKind::MonsterRespawn, respawned("8")));
        assert_eq!(
            read(GameEventKind::MonsterRespawn, respawned("2,3")),
            [
                GameEvent::MonsterRespawn {
                    mon_map_id: MonMapId(2)
                },
                GameEvent::MonsterRespawn {
                    mon_map_id: MonMapId(3)
                },
            ]
        );
    }

    #[test]
    fn auras_report_their_target_and_whether_it_is_you() {
        let packet = json!({ "type": "json", "dataObj": { "cmd": "ct", "a": [
            { "cmd": "aura+", "cInf": "p:28552", "tInf": "m:1", "auras": [{ "nam": "Focus", "dur": 10, "icon": "iwd1,ied1", "isNew": true }] },
            { "cmd": "aura+", "cInf": "p:28552", "tInf": "p:28552", "auras": [{ "nam": "Royal Resolve", "dur": 6 }] },
            { "cmd": "aura+", "cInf": "p:28554", "tInf": "p:28554", "auras": [{ "nam": "Shield", "icon": "" }] },
            { "cmd": "aura-", "tInf": "p:28552", "aura": { "nam": "Stacks Consumed" } },
            { "cmd": "aura++", "tInf": "m:2", "auras": [{ "nam": "Counter Attack", "dur": 5 }] },
            { "cmd": "aura--", "tInf": "m:2", "aura": { "nam": "Counter Attack" } },
            { "cmd": "aura--", "tInf": "p:28552", "aura": { "nam": "Fury", "stk": 2 } },
            null,
        ] } });
        let added = |name: &str, target_type, target_id, is_self, duration, icon: Option<&str>| {
            GameEvent::AuraAdded {
                name: name.into(),
                target_type,
                target_id,
                is_self,
                duration,
                icon: icon.map(Into::into),
            }
        };
        assert!(wanted(GameEventKind::AuraAdded, packet.clone()));
        assert_eq!(
            read(GameEventKind::AuraAdded, packet.clone()),
            [
                added(
                    "Focus",
                    TargetType::Monster,
                    1,
                    false,
                    Some(10.0),
                    Some("iwd1,ied1")
                ),
                added(
                    "Royal Resolve",
                    TargetType::Player,
                    28552,
                    true,
                    Some(6.0),
                    None
                ),
                added("Shield", TargetType::Player, 28554, false, None, None),
                added(
                    "Counter Attack",
                    TargetType::Monster,
                    2,
                    false,
                    Some(5.0),
                    None
                ),
            ]
        );
        assert_eq!(
            read(GameEventKind::AuraRemoved, packet),
            [
                GameEvent::AuraRemoved {
                    name: "Stacks Consumed".into(),
                    target_type: TargetType::Player,
                    target_id: 28552,
                    is_self: true,
                },
                GameEvent::AuraRemoved {
                    name: "Counter Attack".into(),
                    target_type: TargetType::Monster,
                    target_id: 2,
                    is_self: false,
                },
            ]
        );
    }

    #[test]
    fn messages_come_from_monster_animations_and_server_lines() {
        let fight = json!({ "type": "json", "dataObj": { "cmd": "ct", "anims": [
            { "fx": "m", "animStr": "ChargeA", "msg": "You shall listen.", "cInf": "m:1", "tInf": "m:1", "strFrame": "Boss" },
            { "animStr": "Attack1", "cInf": "p:28552", "tInf": "m:1", "strFrame": "Boss" },
            { "fx": "p", "animStr": "Apocalypse", "msg": ["Swordhaven falls", " and so do you."], "cInf": "m:2", "tInf": "p:28552", "strFrame": "r3" },
        ] } });
        let line = json!({ "type": "json", "dataObj": { "cmd": "umsg", "s": "We move closer to wiping the slate clean." } });
        assert!(
            wanted(GameEventKind::Message, fight.clone())
                && wanted(GameEventKind::Message, line.clone())
        );
        assert_eq!(
            read(GameEventKind::Message, fight),
            [
                GameEvent::Message {
                    text: "You shall listen.".into(),
                    mon_map_id: Some(MonMapId(1))
                },
                GameEvent::Message {
                    text: "Swordhaven falls, and so do you.".into(),
                    mon_map_id: Some(MonMapId(2))
                }
            ]
        );
        assert_eq!(
            read(GameEventKind::Message, line),
            [GameEvent::Message {
                text: "We move closer to wiping the slate clean.".into(),
                mon_map_id: None
            }]
        );
    }

    #[test]
    fn added_items_report_whether_they_are_temporary() {
        let packet = json!({ "type": "json", "dataObj": { "cmd": "addItems", "items": {
            "87": { "ItemID": 87, "sName": "Treeant Branch", "iQty": 1, "bTemp": true, "iStk": 1 }
        } } });
        assert!(wanted(GameEventKind::ItemAdded, packet.clone()));
        assert_eq!(
            read(GameEventKind::ItemAdded, packet),
            [GameEvent::ItemAdded {
                item_id: 87,
                name: "Treeant Branch".into(),
                quantity: 1,
                temp: true
            }]
        );
    }

    #[test]
    fn a_quest_turn_in_reports_only_when_the_server_accepts_it() {
        let done = |success: u8| json!({ "type": "json", "dataObj": { "cmd": "ccqr", "QuestID": 6552, "bSuccess": success, "sName": "Power UP!", "msg": "" } });
        assert!(wanted(GameEventKind::QuestCompleted, done(1)));
        assert_eq!(
            read(GameEventKind::QuestCompleted, done(1)),
            [GameEvent::QuestCompleted {
                quest_id: 6552,
                name: "Power UP!".into()
            }]
        );
        assert_eq!(read(GameEventKind::QuestCompleted, done(0)), []);
    }

    #[test]
    fn a_zone_change_reports_the_zone_it_sets() {
        let packet =
            json!({ "type": "json", "dataObj": { "cmd": "event", "args": { "zoneSet": "A" } } });
        assert_eq!(
            read(GameEventKind::Zone, packet),
            [GameEvent::Zone { zone: "A".into() }]
        );
    }
}
