use std::{cell::RefCell, collections::HashMap, rc::Rc};

use serde::Deserialize;

use super::{ReplaceMonsterLine, player::MoveToAreaPacket};
use crate::bridge::{Event, packets::wire};

#[derive(Default)]
pub(crate) struct WorldState {
    area: RefCell<Option<Area>>,
}

struct Area {
    assigned: Rc<MoveToAreaPacket>,
    positions: Option<HashMap<i32, Option<Position>>>,
}

struct Position {
    index: i32,
    cell: String,
}

impl Area {
    // AQW's initMonsters builds one avatar per monmap entry, in order. Multiple
    // entries can share a slot, with only the active avatar attached to its leaf.
    fn positions(&mut self) -> &mut HashMap<i32, Option<Position>> {
        self.positions.get_or_insert_with(|| {
            #[derive(Deserialize)]
            struct Placement {
                #[serde(rename = "MonMapID", default, deserialize_with = "wire::integer")]
                id: Option<i32>,
                #[serde(rename = "strFrame", default, deserialize_with = "wire::text")]
                cell: String,
            }

            let mut positions = HashMap::new();
            let Some(rows) = self
                .assigned
                .monmap
                .as_ref()
                .and_then(|raw| serde_json::from_str::<Vec<Placement>>(raw.get()).ok())
            else {
                return positions;
            };
            for (index, row) in rows.into_iter().enumerate() {
                let Some(id) = row.id.filter(|id| *id > 0) else {
                    return HashMap::new();
                };
                positions
                    .entry(id)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(Position {
                        index: index as i32,
                        cell: row.cell,
                    }));
            }
            positions
        })
    }
}

impl WorldState {
    pub(crate) fn reset(&self) {
        self.area.take();
    }

    pub(crate) fn observe(&self, event: &Event) {
        let Event::ExtensionResponse { packet } = event else {
            return;
        };
        match packet.command() {
            Some("moveToArea") => {
                self.reset();
                if !packet.is_local()
                    && let Some(assigned) = packet.read::<MoveToAreaPacket>()
                {
                    self.area.replace(Some(Area {
                        assigned,
                        positions: None,
                    }));
                }
            }
            Some("spcs") => {
                let mut area = self.area.borrow_mut();
                let Some(area) = area.as_mut() else { return };
                let id = packet
                    .read::<ReplaceMonsterLine>()
                    .and_then(|line| wire::whole::<i32>(line.id?))
                    .filter(|id| *id > 0);
                if let Some(id) = id {
                    area.positions().remove(&id);
                } else {
                    area.positions = Some(HashMap::new());
                }
            }
            _ => {}
        }
    }

    pub(super) fn assigned(&self) -> Option<Rc<MoveToAreaPacket>> {
        self.area
            .borrow()
            .as_ref()
            .map(|area| area.assigned.clone())
    }

    pub(super) fn position(&self, id: f64, cell: Option<&str>) -> Option<i32> {
        let id = wire::whole::<i32>(id)?;
        let mut area = self.area.borrow_mut();
        let slot = area.as_mut()?.positions().get(&id)?.as_ref()?;
        cell.is_none_or(|cell| cell.eq_ignore_ascii_case(&slot.cell))
            .then_some(slot.index)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Bridge, Loader, from_json},
        domain::world::{area_id, room_number},
    };

    fn transfer(area: serde_json::Value) -> Event {
        let mut body = area;
        body["cmd"] = json!("moveToArea");
        Event::ExtensionResponse {
            packet: json!({"type":"json", "dataObj":body}).to_string().into(),
        }
    }

    #[test]
    fn the_assigned_room_survives_sparse_monster_data_but_never_a_transfer() {
        let loader = Bridge::default();
        let state = loader.state().unwrap();
        let joined = transfer(json!({
            "areaId":"42", "areaName":"test-map-54321", "monmap":[null, {"MonMapID":"7"}]
        }));
        state.observe(&joined);
        assert_eq!(area_id(&loader).unwrap(), 42.0);
        assert_eq!(room_number(&loader).unwrap(), Some(54321));
        assert_eq!(state.world.assigned().unwrap().map, "test-map");
        assert_eq!(state.world.position(7.0, None), None);

        state.observe(&transfer(
            json!({"areaId":43,"strMapName":"house", "areaName":"owner-1"}),
        ));
        assert_eq!(area_id(&loader).unwrap(), 43.0);
        assert_eq!(state.world.assigned().unwrap().map, "house");
        state.observe(&transfer(json!({"areaId":null,"areaName":false})));
        assert!(area_id(&loader).is_err());
        assert!(room_number(&loader).is_err());

        let local = Event::parse(
            "onExtensionResponse",
            &[from_json(json!([
                "json",
                "moveToArea",
                r#"{"type":"json","dataObj":{"cmd":"moveToArea","areaId":80}}"#,
                true
            ]))],
        )
        .unwrap()
        .unwrap();
        for end in [
            local,
            Event::Connection {
                status: "OnConnectionLost".into(),
            },
            Event::ExtensionResponse {
                packet: r#"{"type":"str","dataObj":["loginResponse","-1","true"]}"#.into(),
            },
        ] {
            state.observe(&joined);
            state.observe(&end);
            assert!(state.world.assigned().is_none());
        }
    }

    #[test]
    fn only_unambiguous_current_slots_can_hint_a_live_read() {
        let world = WorldState::default();
        let joined = |slot| {
            transfer(json!({
                "areaName":"lair-1","areaId":42,
                "monmap":[
                    {"MonMapID":"1","strFrame":"r1"},
                    {"MonMapID":2,"strFrame":"r2"},
                    {"MonMapID":1,"strFrame":"r3"},
                    {"MonMapID":slot,"strFrame":"r4"}
                ]
            }))
        };
        for slot in 3..=512 {
            world.observe(&joined(slot));
            assert_eq!(world.position(1.0, None), None);
            assert_eq!(world.position(2.0, Some("R2")), Some(1));
            assert_eq!(world.position(2.0, Some("r4")), None);
            assert_eq!(world.position(f64::from(slot), None), Some(3));
            if slot > 3 {
                assert_eq!(world.position(f64::from(slot - 1), None), None);
            }
        }
        world.observe(&Event::ExtensionResponse {
            packet: r#"{"type":"str","dataObj":["spcs","-1","2","502"]}"#.into(),
        });
        assert_eq!(world.position(2.0, None), None);
        assert_eq!(world.position(512.0, None), Some(3));
        world.observe(&Event::ExtensionResponse {
            packet: r#"{"type":"str","dataObj":["spcs","-1","?","502"]}"#.into(),
        });
        assert_eq!(world.position(512.0, None), None);
        world.observe(&joined(3));
        assert_eq!(world.position(2.0, None), Some(1));
        world.reset();
        assert_eq!(world.position(2.0, None), None);
    }
}
