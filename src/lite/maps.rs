use std::time::Duration;

use mira_protocol::{
    map::{self, MapFile},
    model::auth::Readiness,
    state::world::World,
};
use serde_json::json;

use crate::{
    bridge::{BridgeError, Value, from_json, paths},
    net::{HttpRequest, Net},
};

fn map_path(file: &str) -> Option<String> {
    let name = file.trim_start_matches('/');
    if name.is_empty()
        || name.contains(['\\', '?', '#', '%'])
        || name.split('/').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    Some(format!("gamefiles/maps/{}", name.to_lowercase()))
}

pub(super) fn load(
    net: &Net,
    file: &str,
) -> Option<impl Future<Output = Option<MapFile>> + Send + 'static> {
    let response = net.fetch(HttpRequest {
        method: reqwest::Method::GET,
        url: net.game_url(&map_path(file)?).ok()?,
        headers: Vec::new(),
        body: None,
    });
    Some(async move {
        let bytes = tokio::time::timeout(Duration::from_secs(8), async {
            let response = response.await.ok()?;
            if response.status != 200 {
                return None;
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.body.next_chunk().await.ok()? {
                if bytes.len() + chunk.len() > map::MAX_BYTES {
                    return None;
                }
                bytes.extend(chunk);
            }
            Some(bytes)
        })
        .await
        .ok()??;
        tokio::task::spawn_blocking(move || MapFile::read(&bytes).ok())
            .await
            .ok()?
    })
}

pub(super) fn read(
    world: &World,
    readiness: Readiness,
    callback: &'static str,
    args: &[Value],
) -> Option<Result<Value, BridgeError>> {
    if callback == "world.getJumpChoices" && readiness < Readiness::Ready {
        return Some(Ok(if readiness == Readiness::Offline {
            Value::Null
        } else {
            Value::Object(Default::default())
        }));
    }
    let (map, cell, pad) = world.location().unwrap_or_default();
    let file = world.map_file.as_ref();
    let cells = || {
        if readiness < Readiness::InWorld {
            return Some(Value::List(Vec::new()));
        }
        Some(Value::List(
            file?
                .cells
                .iter()
                .map(|c| Value::String(c.name.clone()))
                .collect(),
        ))
    };
    let pads = || {
        if readiness < Readiness::InWorld {
            return Some(&[][..]);
        }
        Some(
            file?
                .cell(cell)
                .map_or(&[][..], |cell| cell.pads.as_slice()),
        )
    };
    let pad_names = || {
        Some(Value::List(
            pads()?
                .iter()
                .filter(|p| p.is_standard())
                .map(|p| Value::String(p.name.clone()))
                .collect(),
        ))
    };
    let reply = match (callback, args) {
        ("world.getCells", []) => cells(),
        ("flash.selectArrayObjects", [Value::String(path), Value::String(key)])
            if path == paths::MAP_LABELS && key == "name" =>
        {
            cells().map(|value| Value::String(crate::bridge::to_json(value).to_string()))
        }
        ("world.getCellPads", []) => pad_names(),
        ("world.getJumpChoices", [Value::Bool(include)]) => {
            let mut row = json!({"map":map,"cell":cell,"label":cell,"pad":pad,"area":world.area_name,"house":world.house});
            if *include && let Some(cells) = cells() {
                row["cells"] = crate::bridge::to_json(cells);
            }
            if let Some(pads) = pad_names() {
                row["pads"] = crate::bridge::to_json(pads);
            }
            file.map(|_| from_json(row))
        }
        ("flash.isNull", [Value::String(path)]) => {
            let name = path
                .strip_prefix(paths::MAP_OBJECT)
                .filter(|s| !s.is_empty() && !s.contains('.'))?;
            pads().map(|pads| Value::Bool(!pads.iter().any(|p| p.name == name)))
        }
        _ => return None,
    };
    Some(reply.ok_or_else(|| {
        BridgeError::Native(
            "Mira couldn’t read this map’s cells or pads. Switch to regular Mira to navigate it."
                .into(),
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_choices_list_standard_names_but_exact_lookups_include_custom_destinations() {
        let mut world = World::default();
        world.identify(mira_protocol::EntityId(7), "Hero");
        world.apply(
            "moveToArea",
            &json!({"areaId":42,"strMapName":"cave"}),
            std::time::Instant::now(),
        );
        world.map_file = Some(MapFile {
            cells: vec![map::Cell {
                name: "Enter".into(),
                pads: [
                    "LeftDown", "Spawn", "top", "Down", "Forge", "Left", "Right", "Up", "Bottom",
                    "Center",
                ]
                .into_iter()
                .map(|name| map::Pad {
                    name: name.into(),
                    x: 0,
                    y: 0,
                })
                .collect(),
            }],
        });
        let call = |callback, args: &[Value]| {
            crate::bridge::to_json(
                read(&world, Readiness::Ready, callback, args)
                    .unwrap()
                    .unwrap(),
            )
        };
        let choices = json!([
            "Spawn", "top", "Down", "Left", "Right", "Up", "Bottom", "Center"
        ]);
        assert_eq!(call("world.getCellPads", &[]), choices);
        assert_eq!(
            call("world.getJumpChoices", &[Value::Bool(true)])["pads"],
            choices
        );
        for (name, missing) in [
            ("Spawn", false),
            ("Forge", false),
            ("spawn", true),
            ("Top", true),
        ] {
            let path = Value::String(format!("world.map.{name}"));
            assert_eq!(call("flash.isNull", &[path]), missing, "{name}");
        }
    }

    #[test]
    fn files_stay_in_the_game_map_directory() {
        assert_eq!(
            map_path("/Season/Forest.swf").unwrap(),
            "gamefiles/maps/season/forest.swf"
        );
        for file in [
            "",
            "../other",
            "a/../other",
            "/%2e%2e/private",
            "a\\..\\escape",
        ] {
            assert!(map_path(file).is_none());
        }
    }
}
