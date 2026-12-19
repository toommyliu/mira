use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::{player, world};
use crate::bridge::{self, BridgeError, Loader};

const PRIVATE: RangeInclusive<u32> = 1_001..=99_999;
const RANDOM: RangeInclusive<u32> = 10_000..=99_999;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub(crate) enum Rooms {
    Public,
    Private { room: Option<PrivateRoom> },
}

impl Default for Rooms {
    fn default() -> Self {
        Self::Private { room: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub(crate) struct PrivateRoom(u32);

impl PrivateRoom {
    pub(crate) fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if input.is_empty() || !input.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        input.parse::<u32>().ok()?.try_into().ok()
    }

    pub(crate) fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for PrivateRoom {
    type Error = &'static str;

    fn try_from(number: u32) -> Result<Self, Self::Error> {
        if PRIVATE.contains(&number) {
            Ok(Self(number))
        } else {
            Err("a private room is from 1,001 to 99,999")
        }
    }
}

impl From<PrivateRoom> for u32 {
    fn from(room: PrivateRoom) -> Self {
        room.0
    }
}

pub(super) fn destination(
    loader: &impl Loader,
    map: &str,
    rooms: Rooms,
) -> Result<Option<String>, BridgeError> {
    let map = map.trim();
    let (name, explicit) = player::split_room(map);
    let same_map =
        bridge::player::get_map(loader)?.is_some_and(|here| here.eq_ignore_ascii_case(name));
    let current = if same_map {
        world::room_number(loader)?
    } else {
        None
    };
    if let Some(room) = explicit {
        let matches = room.parse().is_ok_and(|room: u32| current == Some(room));
        return Ok((!matches).then(|| map.to_owned()));
    }
    Ok(resolve(map, rooms, same_map, current, random))
}

fn resolve(
    map: &str,
    rooms: Rooms,
    same_map: bool,
    current: Option<u32>,
    random: impl FnOnce() -> u32,
) -> Option<String> {
    if map.is_empty() {
        return Some(String::new());
    }
    let private = current.is_some_and(|room| PRIVATE.contains(&room));
    match rooms {
        Rooms::Public => (!same_map || private).then(|| map.to_owned()),
        Rooms::Private { room: Some(room) } => {
            (current != Some(room.get())).then(|| format!("{map}-{}", room.get()))
        }
        Rooms::Private { room: None } => (!private).then(|| format!("{map}-{}", random())),
    }
}

fn random() -> u32 {
    let mut bytes = [0; 4];
    let random = match getrandom::getrandom(&mut bytes) {
        Ok(()) => u32::from_le_bytes(bytes),
        Err(_) => 0,
    };
    RANDOM.start() + random % (RANDOM.end() - RANDOM.start() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bridge::Value, domain::testing::FakeLoader};

    fn pinned(room: u32) -> Rooms {
        Rooms::Private {
            room: Some(room.try_into().unwrap()),
        }
    }

    #[test]
    fn a_bare_map_goes_where_the_rooms_setting_says() {
        for (rooms, expected) in [
            (Rooms::Public, "yulgar"),
            (Rooms::default(), "yulgar-54321"),
            (pinned(4242), "yulgar-4242"),
        ] {
            assert_eq!(
                resolve("yulgar", rooms, false, None, || 54_321).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn a_random_private_room_keeps_the_player_in_a_private_room_of_the_same_map() {
        for (room, expected) in [
            (Some(1_001), None),
            (Some(20_000), None),
            (Some(1_000), Some("Yulgar-54321")),
            (None, Some("Yulgar-54321")),
        ] {
            assert_eq!(
                resolve("Yulgar", Rooms::default(), true, room, || 54_321).as_deref(),
                expected,
                "{room:?}"
            );
        }
    }

    #[test]
    fn only_the_current_map_needs_a_room_lookup() {
        let loader = FakeLoader::new(|callback, args| {
            Ok(match callback {
                "player.getMap" => Value::String("yulgar".into()),
                "flash.getGameObject" if args == ["world.strAreaName".into()] => {
                    Value::String(r#""yulgar-20000""#.into())
                }
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(destination(&loader, " Yulgar ", Rooms::default()), Ok(None));
        assert_eq!(destination(&loader, "yulgar", pinned(20_000)), Ok(None));
        assert_eq!(
            destination(&loader, "yulgar", pinned(4242)),
            Ok(Some("yulgar-4242".into()))
        );
        let rooms_read = loader.count("flash.getGameObject");
        for rooms in [Rooms::Public, Rooms::default(), pinned(4242)] {
            assert_eq!(
                destination(&loader, "bossmap-7", rooms),
                Ok(Some("bossmap-7".into()))
            );
            assert_eq!(destination(&loader, "", rooms), Ok(Some(String::new())));
            destination(&loader, "battleon", rooms).unwrap();
        }
        assert_eq!(loader.count("flash.getGameObject"), rooms_read);
    }

    #[test]
    fn random_rooms_are_high_private_rooms() {
        for _ in 0..1_000 {
            assert!(RANDOM.contains(&random()));
        }
    }

    #[test]
    fn a_private_room_is_a_whole_number_from_1001_to_99999() {
        for (input, number) in [("1001", 1_001), (" 4242 ", 4_242), ("99999", 99_999)] {
            assert_eq!(
                PrivateRoom::parse(input).map(PrivateRoom::get),
                Some(number)
            );
        }
        for input in ["", "0", "1000", "+5000", "12a", "100000", "-1"] {
            assert_eq!(PrivateRoom::parse(input), None, "{input}");
        }
    }
}
