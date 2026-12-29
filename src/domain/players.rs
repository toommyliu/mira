use serde::{Deserialize, Deserializer, de::IgnoredAny};

use super::{
    State, auras,
    inventory::{row, rows},
};
use crate::bridge::{self, BridgeError, Format, Loader, Packet, Value, packets::wire};

pub(crate) struct PlayerUpdate {
    pub(crate) username: String,
    pub(crate) afk: Option<bool>,
    pub(crate) cell: Option<String>,
    pub(crate) pad: Option<String>,
    pub(super) vitals: Vitals,
    pub(crate) joined: bool,
}

#[derive(Deserialize)]
pub(crate) struct PlayerUpdatePacket {
    #[serde(rename = "unm", deserialize_with = "wire::text")]
    username: String,
    #[serde(rename = "o", default)]
    changes: Changes,
}

#[derive(Default, Deserialize)]
struct Changes {
    #[serde(default, deserialize_with = "flagged")]
    afk: Option<bool>,
    #[serde(rename = "strFrame")]
    cell: Option<String>,
    #[serde(rename = "strPad")]
    pad: Option<String>,
    #[serde(rename = "intState", default, deserialize_with = "wire::integer")]
    state: Option<i32>,
    #[serde(rename = "intHP", default, deserialize_with = "wire::integer")]
    hp: Option<i32>,
    #[serde(rename = "intMP", default, deserialize_with = "wire::integer")]
    mp: Option<i32>,
    #[serde(rename = "strUsername")]
    everything: Option<IgnoredAny>,
}

fn flagged<'de, D: Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    wire::flag(input).map(Some)
}

impl Packet for PlayerUpdatePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "uotls";
}

impl Changes {
    fn update(&self, username: &str) -> PlayerUpdate {
        PlayerUpdate {
            username: username.to_owned(),
            afk: self.afk,
            cell: self.cell.clone(),
            pad: self.pad.clone(),
            vitals: Vitals {
                state: self.state,
                hp: self.hp,
                mp: self.mp,
                ..Vitals::default()
            },
            joined: self.everything.is_some(),
        }
    }
}

impl From<&PlayerUpdatePacket> for PlayerUpdate {
    fn from(packet: &PlayerUpdatePacket) -> Self {
        packet.changes.update(&packet.username)
    }
}

#[derive(Deserialize)]
pub(crate) struct PlayerUpdateLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    username: String,
    #[serde(deserialize_with = "line_changes")]
    changes: Changes,
}

fn line_changes<'de, D: Deserializer<'de>>(input: D) -> Result<Changes, D::Error> {
    let mut changes = Changes::default();
    for field in String::deserialize(input)?.split(',') {
        let Some((key, value)) = field.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "afk" => changes.afk = Some(value == "true"),
            "strFrame" => changes.cell = Some(value.to_owned()),
            "strPad" => changes.pad = Some(value.to_owned()),
            "intState" => changes.state = value.parse().ok(),
            "intHP" => changes.hp = value.parse().ok(),
            "intMP" => changes.mp = value.parse().ok(),
            _ => {}
        }
    }
    Ok(changes)
}

impl Packet for PlayerUpdateLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "uotls";
}

impl From<&PlayerUpdateLine> for PlayerUpdate {
    fn from(line: &PlayerUpdateLine) -> Self {
        line.changes.update(&line.username)
    }
}

pub(crate) use mira_protocol::Vitals;

#[derive(Deserialize)]
pub(crate) struct ExitAreaLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    _id: IgnoredAny,
    #[serde(deserialize_with = "wire::text")]
    pub(crate) username: String,
}

impl Packet for ExitAreaLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "exitArea";
}

pub(crate) use mira_protocol::{Position, RoomPlayer};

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
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            std::iter::once(&w.me)
                .chain(&w.room.players)
                .cloned()
                .collect()
        }));
    }

    Ok(rows(bridge::players::get_all(loader)?, player_from))
}

pub(crate) fn get(loader: &impl Loader, username: &str) -> Result<Option<RoomPlayer>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| w.player(username).cloned()));
    }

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
