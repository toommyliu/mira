use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

use super::{
    State,
    auras::{self, Aura},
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
    #[serde(rename = "intMP")]
    mp: Option<IgnoredAny>,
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
            "intMP" => changes.mp = Some(IgnoredAny),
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

#[derive(Clone, Copy, Deserialize)]
pub(super) struct Vitals {
    #[serde(rename = "intState", default, deserialize_with = "wire::integer")]
    state: Option<i32>,
    #[serde(rename = "intHP", default, deserialize_with = "wire::integer")]
    hp: Option<i32>,
    #[serde(rename = "intMP")]
    mp: Option<IgnoredAny>,
}

impl Vitals {
    pub(super) fn state(self) -> Option<State> {
        self.state.and_then(State::from_game)
    }

    pub(super) fn combat_state(self) -> Option<State> {
        if self.hp.is_some_and(|hp| hp <= 0) {
            Some(State::Dead)
        } else {
            self.state()
        }
    }

    pub(super) fn may_revive(self) -> bool {
        self.hp.is_some_and(|hp| hp > 0)
            || matches!(self.state(), Some(State::Idle | State::Combat))
    }

    pub(super) fn recovery(self) -> bool {
        self.hp.is_some() || self.mp.is_some()
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Position {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RoomPlayer {
    name: String,
    username: String,
    user_id: i32,
    pub(crate) position: Option<Position>,
    pub(crate) cell: String,
    pub(crate) pad: String,
    hp: f64,
    max_hp: f64,
    mp: f64,
    max_mp: f64,
    level: f64,
    state: Option<State>,
    afk: bool,
    auras: Vec<Aura>,
}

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
    use crate::domain::testing::FakeLoader;

    fn object(fields: &[(&str, Value)]) -> Value {
        Value::Object(
            fields
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn text(value: &str) -> Value {
        Value::String(value.into())
    }

    #[test]
    fn players_in_the_room_report_their_id_position_and_auras() {
        let loader = FakeLoader::new(|callback, args| {
            Ok(match callback {
                "players.getAll" => Value::List(vec![
                    object(&[
                        ("name", text("Player1")),
                        ("username", text("player1")),
                        ("userId", Value::Number(26_909.0)),
                        ("x", Value::Number(139.0)),
                        ("y", Value::Number(332.0)),
                        ("cell", text("Enter")),
                        ("pad", text("Spawn")),
                        ("hp", Value::Number(900.0)),
                        ("maxHp", Value::Number(1000.0)),
                        ("mp", Value::Number(50.0)),
                        ("maxMp", Value::Number(100.0)),
                        ("level", Value::Number(100.0)),
                        ("state", Value::Number(2.0)),
                        ("afk", Value::Bool(true)),
                        (
                            "auras",
                            Value::List(vec![object(&[("name", text("Burn"))])]),
                        ),
                    ]),
                    object(&[
                        ("name", text("No username")),
                        ("userId", Value::Number(1.0)),
                    ]),
                    object(&[("username", text("player3"))]),
                ]),
                "players.get" => {
                    assert_eq!(args, [text("player2")]);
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
