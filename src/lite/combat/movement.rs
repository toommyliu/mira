use mira_protocol::{MapItemId, MonMapId, state::world::World, wire::encode};

use super::{BridgeError, Combat, Value, integer, text};

fn field(text: &str) -> bool {
    !text.is_empty() && !text.contains(['%', '\0'])
}

impl Combat {
    pub(super) fn movement(
        &mut self,
        world: &mut World,
        callback: &str,
        args: &[Value],
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Option<Result<Value, BridgeError>> {
        let arg = |i| args.get(i).and_then(text);
        let Some((area, me)) = world.area().zip(world.me()) else {
            return Some(Ok(match callback {
                "player.joinMap"
                | "player.jump"
                | "skua.jumpCorrectRoom"
                | "skua.walkTo"
                | "world.setSpawnPoint"
                | "world.getMapItem"
                | "settings.provokeCell" => Value::Undefined,
                "player.walkTo" | "player.rest" | "world.requestMonsterDrops" => Value::Bool(false),
                "player.goToPlayer" => Value::Null,
                _ => return None,
            }));
        };
        match callback {
            "player.joinMap" => {
                let map = arg(0)?;
                let cell = arg(1).unwrap_or("Enter");
                let pad = arg(2).unwrap_or("Spawn");
                if ![map, cell, pad, &me.username].into_iter().all(field) || world.dead() {
                    return Some(Ok(Value::Undefined));
                }
                let packet = encode::transfer_to(area, &me.username, map, cell, pad);
                Some(send(packet).map(|()| {
                    self.stop_auto();
                    world.target = None;
                    world.request_transfer(map, cell, pad);
                    Value::Undefined
                }))
            }
            "player.jump" | "skua.jumpCorrectRoom" => {
                let local =
                    callback == "skua.jumpCorrectRoom" && args.get(3) == Some(&Value::Bool(true));
                Some(
                    self.jump(world, arg(0)?, arg(1).unwrap_or("Spawn"), local, &mut send)
                        .map(|()| Value::Undefined),
                )
            }
            "player.goToPlayer" => {
                let name = arg(0)?;
                if !field(name) || world.dead() || me.vitals.state == Some(2) {
                    return Some(Ok(Value::Null));
                }
                if world.map_file.is_some()
                    && let Some(target) = world
                        .player_named(name)
                        .filter(|p| p.id != me.id && !p.cell.is_empty())
                {
                    let cell = target.cell.clone();
                    let pad = if target.pad.is_empty() {
                        "Spawn".to_owned()
                    } else {
                        target.pad.clone()
                    };
                    if world.here(&cell) {
                        return Some(Ok(Value::String(cell)));
                    }
                    return Some(
                        self.jump(world, &cell, &pad, false, &mut send)
                            .map(|()| Value::String(cell)),
                    );
                }
                Some(send(encode::goto(&name.to_lowercase())).map(|()| Value::Null))
            }
            "player.walkTo" | "skua.walkTo" => {
                let (x, y) = (integer(args.first()?)?, integer(args.get(1)?)?);
                let skua = callback == "skua.walkTo";
                let saved = f64::from(self.walk_speed.unwrap_or(8));
                let speed = match args.get(2) {
                    Some(value) if skua => integer(value)
                        .filter(|&n| n >= 0 && n != 8)
                        .map_or(saved, f64::from),
                    Some(Value::Number(n)) if *n > 0.0 && n.is_finite() => *n,
                    _ => saved,
                };
                if world.dead() {
                    return Some(Ok(Value::Bool(false)));
                }
                Some(send(encode::walk(area, x, y, speed)).map(|()| {
                    world.walk(x, y);
                    if skua {
                        Value::Undefined
                    } else {
                        Value::Bool(true)
                    }
                }))
            }
            "player.rest" => {
                if me.vitals.state != Some(1) {
                    return Some(Ok(Value::Bool(false)));
                }
                Some(
                    send(encode::rest_request())
                        .and_then(|()| send(encode::emote("rest")))
                        .map(|()| Value::Bool(true)),
                )
            }
            "world.setSpawnPoint" => {
                let cell = arg(0).filter(|s| !s.is_empty()).unwrap_or(&me.cell);
                let pad = arg(1).filter(|s| !s.is_empty()).unwrap_or(&me.pad);
                if field(cell) && field(pad) {
                    self.spawn = Some((cell.into(), pad.into()));
                }
                Some(Ok(Value::Undefined))
            }
            "world.getMapItem" => {
                let id = integer(args.first()?)?;
                if id <= 0 {
                    return Some(Ok(Value::Undefined));
                }
                Some(
                    send(encode::get_map_item(area, MapItemId(i64::from(id))))
                        .map(|()| Value::Undefined),
                )
            }
            "world.requestMonsterDrops" => {
                let id = MonMapId(integer(args.first()?)?);
                if !world.monster(id).is_some_and(|m| world.here(&m.cell)) {
                    return Some(Ok(Value::Bool(false)));
                }
                Some(
                    send(format!("%xt%zm%getMonsterDrops%{area}%{id}%"))
                        .map(|()| Value::Bool(true)),
                )
            }
            "settings.provokeCell" => {
                Some(Self::aggro(world, false, send).map(|()| Value::Undefined))
            }
            _ => None,
        }
    }

    pub(in crate::lite) fn jump(
        &mut self,
        world: &mut World,
        cell: &str,
        pad: &str,
        local: bool,
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Result<(), BridgeError> {
        let Some(area) = world.area() else {
            return Ok(());
        };
        if world.locked(cell) || !field(cell) || !field(pad) {
            return Ok(());
        }
        // Map entry acknowledges the latest destination, including forced moves during a reload.
        let local = local || world.map_file.is_none();
        if !local {
            send(encode::move_to_cell(area, cell, pad))?;
        }
        world.move_to_cell(cell, pad);
        self.changed_cell();
        if !local {
            Self::entered(world, send)?;
        }
        Ok(())
    }

    pub(in crate::lite) fn changed_cell(&mut self) {
        self.stop_auto();
        self.aggro.clear();
    }

    pub(in crate::lite) fn entered(
        world: &mut World,
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Result<(), BridgeError> {
        if let Some(area) = world.area() {
            let players = world.unfetched_cellmates();
            if !players.is_empty() {
                send(encode::retrieve_user_datas(area, &players))?;
            }
        }
        Self::aggro(world, true, send)
    }

    fn aggro(
        world: &World,
        aggressive_only: bool,
        mut send: impl FnMut(String) -> Result<(), BridgeError>,
    ) -> Result<(), BridgeError> {
        if let Some(area) = world.area()
            && world.alive()
        {
            let ids: Vec<_> = world
                .monsters()
                .iter()
                .filter(|m| (!aggressive_only || m.aggressive) && m.alive() && world.here(&m.cell))
                .map(|m| m.id)
                .collect();
            if !ids.is_empty() {
                send(encode::aggro_mon(area, &ids))?;
            }
        }
        Ok(())
    }
}
