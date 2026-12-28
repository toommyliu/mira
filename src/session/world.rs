mod skua;
#[cfg(test)]
mod tests;

use std::time::Instant;

use mira_protocol::{
    MonMapId,
    state::world::{MonsterSpawn, Player, World},
};
use serde_json::json;

use crate::{
    bridge::rows::{
        aura_row, aura_rows, integer, matches, number, object, same_name, text, unix_now,
    },
    bridge::{Value, from_json},
};

pub(super) fn read(world: &World, callback: &str, args: &[Value], lite: bool) -> Option<Value> {
    let character = &world.character;
    if !lite && (!character.initialized || world.area().is_none()) {
        return None;
    }
    let first = args.first().unwrap_or(&Value::Null);
    if lite {
        match callback {
            "player.hasAvatar" => {
                return Some(Value::Bool(character.initialized && world.area().is_some()));
            }
            "player.isAlive" => return Some(Value::Bool(world.alive())),
            "player.isInGameAt" | "world.isCellReady" => {
                let here = world.location().is_some_and(|(_, cell, pad)| {
                    text(first).is_some_and(|wanted| cell.eq_ignore_ascii_case(wanted))
                        && args
                            .get(1)
                            .and_then(text)
                            .is_none_or(|wanted| pad.eq_ignore_ascii_case(wanted))
                });
                return Some(Value::Bool(here));
            }
            "world.getPendingMapLoad" => return Some(Value::Null),
            "combat.hasTarget" | "skua.hasTarget" => {
                return Some(Value::Bool(world.target().is_some()));
            }
            "skua.monsterDeath" => {
                return Some(Value::Bool(world.dead() || world.target().is_none()));
            }
            _ => {}
        }
    }

    let me = world.me().filter(|_| character.initialized);
    let v = me.map(|me| me.vitals).unwrap_or_default();
    let known = |n: Option<i32>| if lite { Some(n.unwrap_or_default()) } else { n };
    let now = || tokio::time::Instant::now().into_std();
    Some(match callback {
        "player.getHp" => number(Some(known(v.hp)?)),
        "player.getMaxHp" => number(Some(known(v.max_hp)?)),
        "player.getMp" => number(Some(known(v.mp)?)),
        "player.getMaxMp" => number(Some(known(v.max_mp)?)),
        "player.getLevel" => number(Some(known(me.and_then(|me| me.level))?)),
        "player.getUserId" => Value::Number(me.map_or(0, |me| me.id.0) as f64),
        "player.getCharId" => Value::Number(character.char_id.or(lite.then_some(0))? as f64),
        "player.getClassName" if lite || !me?.class.is_empty() => {
            me.map_or(Value::Null, |me| Value::String(me.class.to_uppercase()))
        }
        "player.getGender" if lite || !character.gender.is_empty() => me
            .map_or(Value::Null, |_| {
                Value::String(character.gender.to_uppercase())
            }),
        "player.isMember" => Value::Bool(character.member.or(lite.then_some(false))?),
        "player.getAvatarState" if v.state.is_some() => number(v.state),
        "player.isAlive" if v.state.is_some() && v.hp.is_some() => Value::Bool(world.alive()),
        "player.isFullyRested" if lite && me.is_none() => Value::Null,
        "player.isFullyRested" => Value::Bool(fully_rested(me?).or(lite.then_some(false))?),
        "player.getMap" if !world.map.is_empty() => Value::String(world.map.clone()),
        "world.getAreaName" if !world.area_name.is_empty() => {
            Value::String(world.area_name.clone())
        }
        "world.getAreaId" => Value::Number(world.area().map_or(0, |id| id.0) as f64),
        "player.getAuras" => {
            me.map_or_else(|| Value::List(Vec::new()), |me| aura_rows(&me.auras, now()))
        }
        "player.getAura" | "player.hasAura" => {
            let now = now();
            let name = text(first)?;
            let aura = me.and_then(|me| {
                me.auras
                    .visible(now)
                    .find(|a| same_name(&a.name, name))
                    .map(|a| (&me.auras, a))
            });
            if callback == "player.hasAura" {
                Value::Bool(aura.is_some())
            } else {
                aura.map_or(Value::Null, |(auras, a)| {
                    aura_row(auras, a, now, unix_now())
                })
            }
        }
        _ if !lite => return None,
        "player.getMap" | "world.getAreaName" => Value::Null,
        "player.getAvatarState" => number(v.hp.map(|hp| i32::from(hp > 0))),
        "player.getGold" => Value::Number(character.gold.unwrap_or_default() as f64),
        "player.getAcs" => Value::Number(character.coins.unwrap_or_default() as f64),
        "player.isAfk" => Value::Bool(me.is_some_and(|me| me.afk)),
        "player.hasActiveBoost" => Value::Bool(character.boosted(text(first)?, now())),
        "player.getCell" => me.map_or(Value::Null, |me| Value::String(me.cell.clone())),
        "player.getPad" => me.map_or(Value::Null, |me| Value::String(me.pad.clone())),
        "player.getPosition" => me
            .and_then(|me| world.position(me))
            .map_or(Value::Null, |(x, y)| {
                Value::List(vec![number(Some(x)), number(Some(y))])
            }),
        "player.getData" | "world.getLocation" => {
            let Some(me) = me else {
                return Some(Value::Null);
            };
            let mut row = json!({
                "strUsername": me.username, "strClassName":me.class, "intLevel":me.level,
                "guild":character.guild.as_ref().map(|name| json!({"Name":name}))
            });
            if callback == "world.getLocation" {
                let (map, cell, pad) = world.location()?;
                row["map"] = map.into();
                row["area"] = world.area_name.clone().into();
                row["cell"] = cell.into();
                row["pad"] = pad.into();
                row["label"] = cell.into();
                row["house"] = world.house.clone().into();
            }
            from_json(row)
        }
        "players.get" => world
            .player_named(text(first)?)
            .map_or(Value::Null, |p| player_row(world, p, now())),
        "players.getAll" => {
            let now = now();
            Value::List(world.players().map(|p| player_row(world, p, now)).collect())
        }
        "combat.getTarget" => world
            .target()
            .map_or(Value::Null, |m| monster_row(world, m, now(), true)),
        "world.isMonsterAvailable" => {
            let id = MonMapId(integer(first)?);
            Value::Bool(world.monster(id).is_some_and(|m| available(world, m)))
        }
        "world.getAvailableMonsterMapIds" => {
            let limit = if *first == Value::Bool(true) {
                1
            } else {
                usize::MAX
            };
            Value::List(
                world
                    .monsters()
                    .iter()
                    .filter(|m| available(world, m))
                    .take(limit)
                    .map(|m| Value::Number(m.id.0 as f64))
                    .collect(),
            )
        }
        "world.getAvailableMonstersHere" => {
            let mut local = world.monsters().iter().filter(|m| available(world, m));
            if *first == Value::Null {
                Value::List(
                    local
                        .map(|m| {
                            object([
                                ("monMapId", Value::Number(m.id.0 as f64)),
                                ("name", Value::String(m.definition.name.clone())),
                            ])
                        })
                        .collect(),
                )
            } else {
                local
                    .find(|m| matches(m, first))
                    .map_or_else(|| Value::List(Vec::new()), |m| Value::Number(m.id.0 as f64))
            }
        }
        "world.getMonster" | "world.findMonster" => {
            let live = callback == "world.getMonster";
            let here = live || args.get(1) == Some(&Value::Bool(true));
            let mut found = None;
            for m in world.monsters() {
                if matches(m, first) && (!live || m.alive()) {
                    if world.here(&m.cell) {
                        found = Some(m);
                        break;
                    }
                    if !here && found.is_none() {
                        found = Some(m);
                    }
                }
            }
            found.map_or(Value::Null, |m| monster_row(world, m, now(), false))
        }
        "world.getMonsters" => {
            let cell = text(first);
            let query = args.get(1).filter(|arg| **arg != Value::Null);
            let first_here = args.get(2).and_then(text);
            let mut result = Vec::new();
            let now = now();
            for m in world.monsters() {
                if cell.is_some_and(|cell| !same_name(cell, &m.cell))
                    || query.is_some_and(|query| !matches(m, query))
                {
                    continue;
                }
                result.push(monster_row(world, m, now, false));
                if first_here.is_some_and(|cell| cell == m.cell) && available(world, m) {
                    break;
                }
            }
            Value::List(result)
        }
        "skua.restReady" => {
            Value::Bool(!world.playing() || me.and_then(fully_rested).unwrap_or(false))
        }
        _ if callback == "flash.getGameObject" || callback.starts_with("skua.") => {
            return skua::read(world, callback, args, now());
        }
        _ => return None,
    })
}

fn fully_rested(player: &Player) -> Option<bool> {
    let v = &player.vitals;
    Some(v.max_hp? > 0 && v.hp? >= v.max_hp? && v.mp? >= v.max_mp?)
}

fn player_row(world: &World, p: &Player, now: Instant) -> Value {
    let position = world.position(p);
    object([
        ("name", Value::String(p.name.clone())),
        ("username", Value::String(p.username.clone())),
        ("userId", Value::Number(p.id.0 as f64)),
        ("cell", Value::String(p.cell.clone())),
        ("pad", Value::String(p.pad.clone())),
        ("x", number(position.map(|(x, _)| x))),
        ("y", number(position.map(|(_, y)| y))),
        ("hp", number(p.vitals.hp)),
        ("maxHp", number(p.vitals.max_hp)),
        ("mp", number(p.vitals.mp)),
        ("maxMp", number(p.vitals.max_mp)),
        ("state", number(p.vitals.state)),
        ("afk", Value::Bool(p.afk)),
        ("level", number(p.level)),
        ("auras", aura_rows(&p.auras, now)),
    ])
}

fn available(world: &World, monster: &MonsterSpawn) -> bool {
    monster.alive() && world.here(&monster.cell)
}

fn monster_row(world: &World, m: &MonsterSpawn, now: Instant, target: bool) -> Value {
    object([
        ("monMapId", Value::Number(m.id.0 as f64)),
        ("monsterId", Value::Number(m.definition.id.0 as f64)),
        ("name", Value::String(m.definition.name.clone())),
        ("race", Value::String(m.definition.race.clone())),
        ("cell", Value::String(m.cell.clone())),
        ("hp", number(m.vitals.hp)),
        ("maxHp", number(m.vitals.max_hp)),
        ("level", number(Some(m.level))),
        (
            "state",
            number(m.vitals.dead().then_some(0).or(m.vitals.state)),
        ),
        ("aggressive", Value::Bool(m.aggressive)),
        ("auras", aura_rows(&m.auras, now)),
        if target {
            ("type", Value::String("monster".into()))
        } else {
            ("available", Value::Bool(available(world, m)))
        },
    ])
}
