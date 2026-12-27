pub(super) use mira_protocol::model::combat::Vitals;
pub(crate) use mira_protocol::model::world::{Position, RoomPlayer};
pub(crate) use mira_protocol::packet::world::{
    ExitAreaLine, PlayerUpdate, PlayerUpdateLine, PlayerUpdatePacket,
};

use super::{
    State, auras,
    inventory::{row, rows},
};
use crate::bridge::{self, BridgeError, Loader, Value};

pub(crate) fn player_from(value: Value) -> Option<RoomPlayer> {
    let mut row = row(value)?;
    let auras = row
        .0
        .remove("auras")
        .map_or_else(Vec::new, auras::from_rows);
    let username = row.text("username");
    let user_id = row.positive("userId")?;
    if username.is_empty() {
        return None;
    }
    let number = |key: &str| row.number(key).unwrap_or(0.0);
    Some(RoomPlayer {
        name: row.text("name"),
        username,
        user_id,
        position: row
            .number("x")
            .zip(row.number("y"))
            .map(|(x, y)| Position { x, y }),
        cell: row.text("cell"),
        pad: row.text("pad"),
        hp: number("hp"),
        max_hp: number("maxHp"),
        mp: number("mp"),
        max_mp: number("maxMp"),
        level: number("level"),
        state: State::from_game(number("state") as i32),
        afk: row.flag("afk"),
        auras,
    })
}

#[expect(clippy::disallowed_methods, reason = "lists everyone in the room")]
pub(crate) fn all(loader: &impl Loader) -> Result<Vec<RoomPlayer>, BridgeError> {
    Ok(rows(bridge::players::get_all(loader)?, player_from))
}

pub(crate) fn get(loader: &impl Loader, username: &str) -> Result<Option<RoomPlayer>, BridgeError> {
    Ok(player_from(bridge::players::get(loader, username.trim())?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::testing::{FakeLoader, value};

    #[test]
    fn players_in_the_room_report_their_id_position_and_auras() {
        let loader = FakeLoader::new(|callback, args| {
            Ok(match callback {
                "players.getAll" => value(json!([
                    { "name": "Player1", "username": "player1", "userId": 26_909,
                      "x": 139, "y": 332, "cell": "Enter", "pad": "Spawn",
                      "hp": 900, "maxHp": 1000, "mp": 50, "maxMp": 100, "level": 100,
                      "state": 2, "afk": true, "auras": [{ "name": "Burn" }] },
                    { "name": "No username", "userId": 1 },
                    { "username": "player3" }
                ])),
                "players.get" => {
                    assert_eq!(args, ["player2".into()]);
                    Value::Null
                }
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(
            serde_json::to_value(all(&loader).unwrap()).unwrap(),
            json!([{
                "name": "Player1", "username": "player1", "userId": 26_909,
                "position": { "x": 139.0, "y": 332.0 }, "cell": "Enter", "pad": "Spawn",
                "hp": 900.0, "maxHp": 1000.0, "mp": 50.0, "maxMp": 100.0, "level": 100.0,
                "state": "combat", "afk": true,
                "auras": [{ "name": "Burn", "value": null, "stack": 1,
                            "category": null, "icon": null, "persistent": false,
                            "duration": 0.0, "expiresAt": null }],
            }])
        );
        assert_eq!(get(&loader, " player2 ").unwrap(), None);
    }
}
