use super::{
    player::{self, Arrival, Refusal},
    players, world,
};
use crate::{
    bridge::{CallError, Event, Loader, Subscription},
    roster::{Place, Viewer},
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Sighting {
    Tab(Place),
    Room { cell: String, pad: String },
    Unseen,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Here {
    pub(crate) server: String,
    pub(crate) map: String,
    pub(crate) room: Option<u32>,
    pub(crate) cell: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Stay,
    Jump { cell: String, pad: String },
    Join(Place),
    Switch { server: String },
    Goto,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lost {
    NotFound,
    LockedZone,
    RoomFull,
    IgnoringGoto,
    Room,
    Cell,
}

pub(crate) fn sight(
    loader: &impl Loader,
    roster: &Viewer,
    username: &str,
) -> Result<Sighting, CallError> {
    if let Some(place) = roster
        .get(username)
        .filter(|listed| !listed.own)
        .and_then(|listed| listed.status.place)
    {
        return Ok(Sighting::Tab(place));
    }
    Ok(match players::get(loader, username)? {
        Some(player) => Sighting::Room {
            cell: player.cell,
            pad: player.pad,
        },
        None => Sighting::Unseen,
    })
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn toward(cell: &str, pad: &str, here: &Here) -> Step {
    if cell.is_empty() || same(cell, &here.cell) {
        Step::Stay
    } else {
        Step::Jump {
            cell: cell.to_owned(),
            pad: pad.to_owned(),
        }
    }
}

pub(crate) fn step(sighting: &Sighting, here: &Here) -> Step {
    match sighting {
        Sighting::Unseen => Step::Goto,
        Sighting::Room { cell, pad } => toward(cell, pad, here),
        Sighting::Tab(there) if !same(&there.server, &here.server) => Step::Switch {
            server: there.server.clone(),
        },
        Sighting::Tab(there)
            if there.room.is_some() && there.room == here.room && same(&there.map, &here.map) =>
        {
            toward(&there.cell, &there.pad, here)
        }
        Sighting::Tab(there) if there.room.is_none() || same(&there.map, world::HOUSE) => {
            Step::Goto
        }
        Sighting::Tab(there) => Step::Join(there.clone()),
    }
}

pub(crate) async fn reach(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    username: &str,
    step: Step,
) -> Result<Option<Lost>, CallError> {
    Ok(match step {
        Step::Stay => None,
        Step::Jump { cell, pad } => {
            let pad = (!pad.is_empty()).then_some(pad.as_str());
            let jumped =
                player::respawned(loader).await? && player::jump(loader, &cell, pad, true).await?;
            (!jumped).then_some(Lost::Cell)
        }
        Step::Join(place) => {
            let joined = player::join(
                loader,
                subscribe,
                &place.area(),
                Some(&place.cell),
                Some(&place.pad),
            )
            .await?
                && world::room_number(loader)? == place.room;
            (!joined).then_some(Lost::Room)
        }
        Step::Switch { .. } | Step::Goto => match player::go_to(loader, subscribe, username).await?
        {
            Arrival::Arrived => None,
            Arrival::Refused(Refusal::LockedZone) => Some(Lost::LockedZone),
            Arrival::Refused(Refusal::RoomFull) => Some(Lost::RoomFull),
            Arrival::Refused(Refusal::IgnoringGoto) => Some(Lost::IgnoringGoto),
            Arrival::Missed => Some(Lost::NotFound),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(server: &str, map: &str, room: Option<u32>, cell: &str) -> Place {
        Place {
            server: server.into(),
            map: map.into(),
            room,
            house: None,
            cell: cell.into(),
            pad: "Left".into(),
        }
    }

    fn jump(cell: &str) -> Step {
        Step::Jump {
            cell: cell.into(),
            pad: "Left".into(),
        }
    }

    #[test]
    fn each_sighting_picks_the_cheapest_move_that_reaches_the_leader() {
        let here = Here {
            server: "Twilly".into(),
            map: "battleon".into(),
            room: Some(1234),
            cell: "Enter".into(),
        };
        let room = |cell: &str| Sighting::Room {
            cell: cell.into(),
            pad: "Left".into(),
        };
        let tab = |server, map, room, cell| Sighting::Tab(place(server, map, room, cell));
        let house = Place {
            house: Some("Leader".into()),
            ..place("Twilly", "house", Some(77), "Basement")
        };
        let cases = [
            (room("enter"), Step::Stay),
            (room(""), Step::Stay),
            (room("r2"), jump("r2")),
            (Sighting::Unseen, Step::Goto),
            (tab("twilly", "Battleon", Some(1234), "ENTER"), Step::Stay),
            (tab("Twilly", "battleon", Some(1234), "r2"), jump("r2")),
            (
                tab("Twilly", "battleon", Some(5), "r2"),
                Step::Join(place("Twilly", "battleon", Some(5), "r2")),
            ),
            (
                tab("Twilly", "yulgar", Some(1234), "r2"),
                Step::Join(place("Twilly", "yulgar", Some(1234), "r2")),
            ),
            (tab("Twilly", "battleon", None, "r2"), Step::Goto),
            (Sighting::Tab(house.clone()), Step::Goto),
            (
                tab("Yorumi", "battleon", Some(1234), "Enter"),
                Step::Switch {
                    server: "Yorumi".into(),
                },
            ),
            (
                Sighting::Tab(Place {
                    server: "Yorumi".into(),
                    ..house.clone()
                }),
                Step::Switch {
                    server: "Yorumi".into(),
                },
            ),
        ];
        for (sighting, expected) in cases {
            assert_eq!(step(&sighting, &here), expected, "{sighting:?}");
        }

        let in_house = Here {
            map: "house".into(),
            room: Some(77),
            ..here
        };
        assert_eq!(
            step(&Sighting::Tab(house.clone()), &in_house),
            jump("Basement")
        );
        assert_eq!(
            step(
                &Sighting::Tab(house),
                &Here {
                    cell: "basement".into(),
                    ..in_house
                }
            ),
            Step::Stay
        );
    }
}
