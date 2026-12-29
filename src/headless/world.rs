use super::{
    ProtocolBackend, Result, field, list, object, optional,
    player::{auras, identity},
};
use crate::{
    bridge::{BridgeError, GameAction, Value, WorldBackend},
    domain::{Readiness, same_name},
};
use mira_protocol::{
    MapItemId, MonMapId, World,
    world::{Monster, MonsterDef},
};

pub(super) fn here(w: &World, monster: &Monster) -> bool {
    w.me().is_some_and(|p| same_name(&p.cell, &monster.cell))
}

pub(super) fn available(w: &World, monster: &Monster) -> bool {
    here(w, monster) && monster.vitals.state.is_some_and(|s| s > 0)
}

pub(super) fn definition<'a>(w: &'a World, monster: &Monster) -> Option<&'a MonsterDef> {
    w.room.definitions.get(&monster.mon_id?)
}

fn matches(w: &World, id: MonMapId, monster: &Monster, query: &Value) -> bool {
    match query {
        Value::Number(n) => *n == id.0 as f64,
        Value::String(name) => {
            name == "*" || definition(w, monster).is_some_and(|def| same_name(name, &def.name))
        }
        _ => false,
    }
}

pub(super) fn find(w: &World, selector: &Value, local: bool, living: bool) -> Option<MonMapId> {
    let Value::Object(fields) = selector else {
        return None;
    };
    let query = fields.get("name").or_else(|| fields.get("monsterMapId"))?;
    let mut first = None;
    for (&id, m) in &w.room.monsters {
        if id.0 <= 0
            || (living && (!available(w, m) || m.vitals.hp.unwrap_or(0) <= 0))
            || !matches(w, id, m, query)
        {
            continue;
        }
        if here(w, m) {
            return Some(id);
        }
        if !local {
            first.get_or_insert(id);
        }
    }
    first
}

pub(super) fn monster_row(w: &World, id: MonMapId, now: i64) -> Value {
    let Some(m) = w.room.monsters.get(&id) else {
        return Value::Null;
    };
    let def = definition(w, m);
    object([
        field("monMapId", id.0),
        field("monsterId", optional(m.mon_id.map(|id| id.0))),
        field("name", def.map(|d| d.name.clone()).unwrap_or_default()),
        field("race", def.map(|d| d.race.clone()).unwrap_or_default()),
        field("cell", m.cell.clone()),
        field("hp", optional(m.vitals.hp)),
        field("maxHp", optional(m.vitals.max_hp)),
        field("level", optional(m.level.or_else(|| def.map(|d| d.level)))),
        field("state", optional(m.vitals.state)),
        field("available", available(w, m)),
        field("aggressive", m.aggressive),
        field("auras", auras(&m.auras, now)),
    ])
}

fn cells(w: &World) -> Value {
    list(
        w.room
            .map
            .iter()
            .flat_map(|map| map.cells.iter())
            .map(|c| c.name.clone().into()),
    )
}

fn pads(w: &World) -> Value {
    let map = w.room.map.as_ref();
    let frame = map
        .and_then(|m| m.cell(&w.me()?.cell))
        .map(|cell| cell.frame);
    list(
        map.into_iter()
            .flat_map(|map| map.pads.iter())
            .filter(|p| Some(p.frame) == frame)
            .map(|p| p.name.clone().into()),
    )
}

impl ProtocolBackend<'_> {
    fn location(&self, choices: Option<bool>) -> Value {
        match self.session.readiness() {
            Readiness::Offline => return Value::Null,
            Readiness::Ready => {}
            _ => return Value::Object(Default::default()),
        }
        self.read(|w| {
            let Some(p) = w.me() else { return Value::Null };
            let mut fields = std::collections::BTreeMap::new();
            if choices.is_none() {
                fields.extend(identity(p).map(|(key, value)| (key.to_owned(), value)));
            }
            fields.insert("map".into(), w.room.map_name.clone().into());
            fields.insert("area".into(), w.room.name.clone().into());
            fields.insert("house".into(), optional(w.room.house_owner.clone()));
            fields.insert("cell".into(), p.cell.clone().into());
            fields.insert("pad".into(), p.pad.clone().into());
            fields.insert("label".into(), p.cell.clone().into());
            if let Some(include) = choices {
                if include {
                    fields.insert("cells".into(), cells(w));
                }
                fields.insert("pads".into(), pads(w));
            }
            Value::Object(fields)
        })
    }
}

impl WorldBackend for ProtocolBackend<'_> {
    fn find_monster(&self, selector: Value, here: bool) -> Result<Value> {
        let now = self.session.now();
        Ok(self
            .read(|w| optional(find(w, &selector, here, false).map(|id| monster_row(w, id, now)))))
    }

    fn get_monster(&self, selector: Value) -> Result<Value> {
        let now = self.session.now();
        let living = matches!(&selector, Value::Object(s) if s.contains_key("name"));
        Ok(self
            .read(|w| optional(find(w, &selector, true, living).map(|id| monster_row(w, id, now)))))
    }

    fn get_monsters(
        &self,
        cell: Option<String>,
        query: Option<Value>,
        first_here: Option<String>,
    ) -> Result<Value> {
        let now = self.session.now();
        Ok(self.read(|w| {
            let mut rows = Vec::new();
            for (&id, m) in &w.room.monsters {
                if cell.as_ref().is_some_and(|c| !same_name(c, &m.cell))
                    || query.as_ref().is_some_and(|q| !matches(w, id, m, q))
                {
                    continue;
                }
                rows.push(monster_row(w, id, now));
                if first_here.as_ref() == Some(&m.cell) && available(w, m) {
                    break;
                }
            }
            Value::List(rows)
        }))
    }

    fn get_available_monster_map_ids(&self, first_only: bool) -> Result<Value> {
        Ok(self.read(|w| {
            list(
                w.room
                    .monsters
                    .iter()
                    .filter(|(_, m)| available(w, m))
                    .take(if first_only { 1 } else { usize::MAX })
                    .map(|(id, _)| id.0.into()),
            )
        }))
    }

    fn get_available_monsters_here(&self, first: Option<Value>) -> Result<Value> {
        Ok(self.read(|w| {
            let mut rows = Vec::new();
            for (&id, m) in &w.room.monsters {
                if !available(w, m) {
                    continue;
                }
                if let Some(query) = &first {
                    if matches(w, id, m, query) {
                        return id.0.into();
                    }
                } else {
                    rows.push(object([
                        field("monMapId", id.0),
                        field(
                            "name",
                            definition(w, m).map(|d| d.name.clone()).unwrap_or_default(),
                        ),
                    ]));
                }
            }
            Value::List(rows)
        }))
    }

    fn is_monster_available(&self, id: f64) -> Result<bool> {
        Ok(self.read(|w| {
            w.room
                .monsters
                .get(&MonMapId(id as i64))
                .is_some_and(|m| available(w, m))
        }))
    }

    fn get_area_id(&self) -> Result<f64> {
        Ok(self.read(|w| w.room.id.map_or(0., |id| id.0 as f64)))
    }

    fn get_area_name(&self) -> Result<Option<String>> {
        Ok(self.read(|w| w.me().map(|_| w.room.name.clone())))
    }

    fn get_location(&self) -> Result<Value> {
        Ok(self.location(None))
    }

    fn get_jump_choices(&self, include_cells: bool) -> Result<Value> {
        Ok(self.location(Some(include_cells)))
    }

    fn get_cells(&self) -> Result<Value> {
        Ok(self.read(cells))
    }

    fn get_cell_pads(&self) -> Result<Value> {
        Ok(self.read(pads))
    }

    fn has_pad(&self, pad: String) -> Result<bool> {
        Ok(self.read(|w| {
            w.room
                .map
                .as_ref()
                .is_none_or(|m| w.me().is_some_and(|p| m.pad(&p.cell, &pad).is_some()))
        }))
    }

    fn is_action_available(&self, action: GameAction) -> Result<bool> {
        Ok(self.session.readiness() == Readiness::Ready
            && self
                .connection()?
                .client
                .available(action, self.session.now()))
    }

    fn is_cell_ready(&self, cell: String, pad: Option<String>) -> Result<bool> {
        Ok(self.session.readiness() == Readiness::Ready
            && self.read(|w| {
                w.me().is_some_and(|p| {
                    same_name(&p.cell, &cell)
                        && pad.as_ref().is_none_or(|pad| same_name(&p.pad, pad))
                })
            }))
    }

    fn get_map_item(&self, id: i32) -> Result<()> {
        if id == 0 {
            return Ok(());
        }
        self.send_action(GameAction::GetMapItem, async move |h| {
            h.get_map_item(MapItemId(id.into())).await
        })?;
        Ok(())
    }

    fn request_monster_drops(&self, id: f64) -> Result<bool> {
        let id = MonMapId(id as i64);
        if id.0 <= 0 || !self.read(|w| w.room.monsters.get(&id).is_some_and(|m| here(w, m))) {
            return Ok(false);
        }
        self.send(async move |h| h.get_monster_drops(id).await)?;
        Ok(true)
    }

    fn take_return_info(&self) -> Result<Value> {
        Ok(optional(self.connection()?.client.return_info.take()))
    }

    fn restore_return_info(&self, saved: Value) -> Result<()> {
        self.connection()?.client.return_info.replace(Some(saved));
        Ok(())
    }

    fn set_spawn_point(&self, cell: Option<String>, pad: Option<String>) -> Result<()> {
        let spawn = self.read(|w| {
            w.me().map(|p| {
                (
                    cell.filter(|s| !s.is_empty())
                        .unwrap_or_else(|| p.cell.clone()),
                    pad.filter(|s| !s.is_empty())
                        .unwrap_or_else(|| p.pad.clone()),
                )
            })
        });
        self.connection()?.client.spawn.replace(spawn);
        Ok(())
    }

    fn get_pending_map_load(&self) -> Result<Option<String>> {
        Ok(None)
    }

    fn load_swf(&self, _: String) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn retry_map_load(&self, _: String) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn reload(&self) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }
}
