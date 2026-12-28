use std::time::Duration;

use tokio::time::sleep;

use super::{POLL, auth, house, packets, player, poll, ready, rooms::Rooms};
use crate::bridge::{
    self, BridgeError, Event, Loader, Packets, Subscription,
    paths::{IS_MY_HOUSE, RETURN_INFO},
};

const ATTEMPTS: u32 = 3;
const ARRIVAL_TIMEOUT: Duration = Duration::from_secs(5);

enum Spot {
    House { username: String },
    Buyhouse,
}

pub(crate) async fn retreat(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    rooms: Rooms,
) -> Result<bool, BridgeError> {
    if !player::can_travel(loader).await? {
        return Ok(false);
    }
    let spot = if has_house(loader)? {
        if in_own_house(loader)? {
            return Ok(true);
        }
        let Some(username) = auth::username(loader)? else {
            return Ok(false);
        };
        Spot::House { username }
    } else {
        Spot::Buyhouse
    };
    let _cleared = match spot {
        Spot::House { .. } => Some(ReturnInfo::clear(loader)?),
        Spot::Buyhouse => None,
    };
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(Duration::from_secs(1 << (attempt - 1))).await;
        }
        let moved = match &spot {
            Spot::House { .. } if home(loader)? => true,
            Spot::House { username } => visit_house(loader, subscribe, username).await?,
            Spot::Buyhouse => {
                player::join(loader, subscribe, "buyhouse", rooms, None, None).await?
            }
        };
        if moved {
            return Ok(true);
        }
        if !bridge::auth::is_logged_in(loader)? {
            return Ok(false);
        }
    }
    Ok(false)
}

fn has_house(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(house::items(loader)?
        .iter()
        .any(|item| item.equipped && item.category == "House"))
}

fn in_own_house(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(!loader.failed_map()
        && bridge::flash::call_game_function0(loader, IS_MY_HOUSE)?.as_deref() == Some("true"))
}

async fn visit_house(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    username: &str,
) -> Result<bool, BridgeError> {
    let _moving = loader.moves().begin();
    if !player::ready_to_transfer(loader, subscribe).await? {
        return Ok(false);
    }
    // A previous download may have failed. Wait for the new house before reading its status.
    let moves = loader
        .progress()
        .map(|_| Packets::<player::MoveToAreaPacket>::subscribe(subscribe));
    let before = loader.moves().departed();
    if !packets::send_to_server(loader, &format!("%xt%zm%house%1%{username}%"))? {
        return Ok(false);
    }
    let sent = loader.moves().departed_since(before);
    let arrived = if let Some(moves) = moves {
        moves
            .answer(ARRIVAL_TIMEOUT, |m| {
                m.map.eq_ignore_ascii_case("house").then_some(())
            })
            .await
            .is_some()
            && super::wait_until_ready(loader).await?
            && in_own_house(loader)?
    } else {
        poll(POLL, ARRIVAL_TIMEOUT, || Ok(home(loader)?.then_some(())))
            .await?
            .is_some()
    };
    if arrived {
        loader.moves().land_sent(sent);
    }
    Ok(arrived)
}

fn home(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(in_own_house(loader)? && ready(loader)?)
}

// On entering a house the game moves the avatar to `world.returnInfo.strCell` instead of the
// spawn cell, so a stale value from another map leaves the avatar in a cell the house lacks.
struct ReturnInfo<'a, L: Loader> {
    loader: &'a L,
    saved: Option<bridge::Value>,
}

impl<'a, L: Loader> ReturnInfo<'a, L> {
    fn clear(loader: &'a L) -> Result<Self, BridgeError> {
        let saved = if bridge::flash::is_null(loader, RETURN_INFO)? {
            None
        } else {
            let saved = bridge::flash::get_game_object(loader, RETURN_INFO)?
                .and_then(|json| serde_json::from_str(&json).ok())
                .map(bridge::from_json);
            bridge::flash::set_game_object(loader, RETURN_INFO, bridge::Value::Null)?;
            saved
        };
        Ok(Self { loader, saved })
    }
}

impl<L: Loader> Drop for ReturnInfo<'_, L> {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.take()
            && let Err(error) = bridge::flash::set_game_object(self.loader, RETURN_INFO, saved)
        {
            tracing::debug!(%error, "couldn't restore the game's return info");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value, to_json},
        domain::testing::{FakeLoader, readiness, value},
    };

    struct Client {
        logged_in: bool,
        house: bool,
        in_house: bool,
        can_travel: bool,
        events: Events,
        return_info: Option<serde_json::Value>,
        return_info_while_moving: Vec<Option<serde_json::Value>>,
        sent: Vec<String>,
        joins: Vec<String>,
    }

    fn client(house: bool, in_house: bool) -> Rc<RefCell<Client>> {
        Rc::new(RefCell::new(Client {
            logged_in: true,
            house,
            in_house,
            can_travel: true,
            events: Events::default(),
            return_info: Some(json!({ "strMap": "battleon", "strCell": "Enter" })),
            return_info_while_moving: Vec::new(),
            sent: Vec::new(),
            joins: Vec::new(),
        }))
    }

    fn loader(client: &Rc<RefCell<Client>>) -> FakeLoader {
        let client = client.clone();
        FakeLoader::new(move |callback, args| {
            let mut client = client.borrow_mut();
            let path = args.first().cloned();
            Ok(match callback {
                "auth.isLoggedIn" => Value::Bool(client.logged_in),
                "player.getReadiness" => readiness(client.logged_in, true, true),
                "house.getItems" => Value::List(if client.house {
                    vec![value(json!({
                        "itemId": 1, "name": "Cozy Cottage", "category": "House", "equipped": true,
                    }))]
                } else {
                    Vec::new()
                }),
                "flash.callGameFunction0" => Value::String(client.in_house.to_string()),
                "flash.isNull" if path == Some("world.returnInfo".into()) => {
                    Value::Bool(client.return_info.is_none())
                }
                "flash.getGameObject" if path == Some("world.returnInfo".into()) => {
                    Value::String(client.return_info.as_ref().unwrap().to_string())
                }
                "flash.setGameObject" => {
                    client.return_info = (args[1] != Value::Null).then(|| to_json(args[1].clone()));
                    Value::Undefined
                }
                "world.getAreaName" => Value::String("battleon-1".into()),
                "flash.getGameObjectS" => Value::String(r#""Alice""#.into()),
                "player.getMap" => Value::String("battleon".into()),
                "player.isAlive" => Value::Bool(true),
                "player.getAvatarState" => Value::Number(1.0),
                "world.isActionAvailable" => Value::Bool(client.can_travel),
                "flash.callGameFunction" => {
                    let snapshot = client.return_info.clone();
                    client.return_info_while_moving.push(snapshot);
                    let Some(Value::String(packet)) = args.get(1) else {
                        panic!("unexpected packet {args:?}");
                    };
                    client.events.publish(&Event::SmartFoxDebug {
                        line: format!("[Sending - STR]: {packet}\n"),
                    });
                    client.sent.push(packet.clone());
                    client.in_house = true;
                    Value::Undefined
                }
                "player.joinMap" => {
                    let snapshot = client.return_info.clone();
                    client.return_info_while_moving.push(snapshot);
                    let Value::String(map) = &args[0] else {
                        panic!("unexpected map {args:?}");
                    };
                    client.joins.push(map.clone());
                    Value::Undefined
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        })
    }

    async fn retreat_with(client: &Rc<RefCell<Client>>, rooms: Rooms) -> Result<bool, BridgeError> {
        let events = Events::default();
        retreat(&loader(client), &|wants| events.subscribe(wants), rooms).await
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_with_a_house_goes_home_with_the_return_info_cleared_on_the_way() {
        let client = client(true, false);
        let before = client.borrow().return_info.clone();
        assert_eq!(retreat_with(&client, Rooms::default()).await, Ok(true));
        let client = client.borrow();
        assert_eq!(client.sent, ["%xt%zm%house%1%Alice%"]);
        assert!(client.joins.is_empty());
        assert_eq!(client.return_info_while_moving, [None]);
        assert_eq!(client.return_info, before);
    }

    #[tokio::test(start_paused = true)]
    async fn going_home_keeps_auto_attack_paused_during_the_travel_cooldown() {
        let client = client(true, false);
        client.borrow_mut().can_travel = false;
        let loader = Rc::new(loader(&client));
        let subscribe = |wants| client.borrow().events.subscribe(wants);
        let watch = player::land_moves(loader.clone(), |wants| {
            client.borrow().events.subscribe(wants)
        });
        tokio::pin!(watch);
        assert!(futures::poll!(&mut watch).is_pending());
        let (home, ()) = tokio::join!(visit_house(&loader, &subscribe, "Alice"), async {
            sleep(POLL).await;
            assert!(client.borrow().sent.is_empty());
            assert!(loader.moves().guarded());
            client.borrow_mut().can_travel = true;
        });
        assert_eq!(home, Ok(true));
        assert_eq!(loader.moves().departed(), 1);
        assert!(!loader.moves().moving());
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_already_home_stays() {
        let client = client(true, true);
        assert_eq!(retreat_with(&client, Rooms::default()).await, Ok(true));
        assert!(client.borrow().sent.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_without_a_house_tries_buyhouse_in_a_private_room_three_times() {
        let client = client(false, false);
        let pinned = Rooms::Private {
            room: Some(4242.try_into().unwrap()),
        };
        assert_eq!(retreat_with(&client, pinned).await, Ok(false));
        let client = client.borrow();
        assert_eq!(client.joins, ["buyhouse-4242"; 3]);
        assert!(client.sent.is_empty());
        assert!(client.return_info_while_moving.iter().all(Option::is_some));
    }

    #[tokio::test(start_paused = true)]
    async fn a_logged_out_player_is_left_alone() {
        let client = client(true, false);
        client.borrow_mut().logged_in = false;
        assert_eq!(retreat_with(&client, Rooms::default()).await, Ok(false));
        assert!(client.borrow().sent.is_empty());
    }
}
