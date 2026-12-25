use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    bridge::{Event, Loader, Packets, Subscription},
    domain::{
        arguments::Name,
        auth,
        world::{self, MonsterQuery},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    AreaId,
    RoomNumber,
    Cells,
    CellPads,
    Monsters {
        cell: Option<Name>,
    },
    Monster {
        query: MonsterQuery,
    },
    MonsterAvailable {
        query: MonsterQuery,
    },
    MonsterDrops {
        query: MonsterQuery,
    },
    SetSpawnPoint {
        cell: Option<String>,
        pad: Option<String>,
    },
    MapItem {
        item_id: i32,
    },
    LoadSwf {
        swf: String,
    },
    Reload,
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::MonsterDrops { query } => reply!(
            Option<Vec<world::Drop>>,
            world::monster_drops(loader, Packets::subscribe(&subscribe), &query).await?
        ),
        Request::SetSpawnPoint { cell, pad } => reply!(
            bool,
            world::set_spawn_point(loader, cell.as_deref(), pad.as_deref()).await?
        ),
        Request::MapItem { item_id } => reply!(bool, world::get_map_item(loader, item_id).await?),
        Request::LoadSwf { swf } => reply!(bool, world::load_swf(loader, &swf).await?),
        Request::Reload => reply!(bool, world::reload(loader).await?),
        Request::Cells => reply!(
            Vec<String>,
            if auth::in_game(loader)? {
                world::cells(loader)?
            } else {
                Vec::new()
            }
        ),
        Request::CellPads => reply!(
            Vec<String>,
            if auth::in_game(loader)? {
                world::cell_pads(loader)?
            } else {
                Vec::new()
            }
        ),
        Request::AreaId => reply!(serde_json::Number, {
            let id = world::area_id(loader)?;
            if id == 0.0 {
                0.into()
            } else {
                serde_json::Number::from_f64(id).unwrap_or_else(|| 0.into())
            }
        }),
        Request::RoomNumber => reply!(Option<u32>, world::room_number(loader)?),
        Request::Monsters { cell } => reply!(
            Vec<world::Monster>,
            world::monsters(loader, cell.as_ref().map(Name::as_str))?
        ),
        Request::Monster { query } => {
            reply!(Option<world::Monster>, world::monster(loader, &query)?)
        }
        Request::MonsterAvailable { query } => {
            reply!(bool, world::monster_available(loader, &query)?)
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness},
    };

    #[tokio::test]
    async fn an_invalid_area_id_uses_the_out_of_game_value() {
        let loader = FakeLoader::new(|_, _| Ok(Value::Number(f64::NAN)));
        assert_eq!(
            serve(&loader, |_| unreachable!(), Request::AreaId).await,
            Ok(json!(0))
        );
    }

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, args| match callback {
            "auth.isLoggedIn" => Ok(Value::Bool(false)),
            "world.getAreaId" => Ok(Value::Number(0.0)),
            "world.getAreaName" | "player.getCell" | "world.findMonster" => Ok(Value::Null),
            "world.getMonsters" => {
                assert_eq!(args, [Value::String("R2".into())]);
                Ok(Value::List(vec![]))
            }
            "world.getAvailableMonstersHere" => Ok(Value::List(vec![])),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        let frogzard = || MonsterQuery::Name("Frogzard".into());
        for (request, expected) in [
            (Request::AreaId, json!(0)),
            (Request::RoomNumber, json!(null)),
            (Request::Cells, json!([])),
            (Request::CellPads, json!([])),
            (
                Request::Monsters {
                    cell: Some("R2".into()),
                },
                json!([]),
            ),
            (Request::Monster { query: frogzard() }, json!(null)),
            (
                Request::MonsterAvailable { query: frogzard() },
                json!(false),
            ),
            (Request::MonsterDrops { query: frogzard() }, json!(null)),
            (
                Request::SetSpawnPoint {
                    cell: None,
                    pad: None,
                },
                json!(false),
            ),
            (Request::MapItem { item_id: 3 }, json!(false)),
            (
                Request::LoadSwf {
                    swf: "town.swf".into(),
                },
                json!(false),
            ),
            (Request::Reload, json!(false)),
        ] {
            let answer = serve(&loader, |wants| events.subscribe(wants), request.clone()).await;
            assert_eq!(answer, Ok(expected), "{request:?}");
        }
    }
}
