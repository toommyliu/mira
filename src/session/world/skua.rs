use std::time::Instant;

use mira_protocol::{
    MonMapId, flex,
    state::world::{AppliedAura, Auras, MonsterSpawn, World},
};
use serde_json::{Value as Json, json};

use super::{Value, integer, same_name, text, unix_now};
use crate::bridge::paths;

fn monster_row(m: &MonsterSpawn) -> Json {
    json!({
        "MonMapID":m.id, "MonID":m.definition.id, "strMonName":m.definition.name, "sRace":m.definition.race,
        "strFrame":m.cell, "iLvl":m.level, "intHP":m.vitals.hp.unwrap_or_default(), "intHPMax":m.vitals.max_hp.unwrap_or_default(),
        "intState":m.vitals.state.unwrap_or_default(), "bRed":i32::from(m.aggressive), "strMonFileName":m.definition.file
    })
}

fn value(aura: &AppliedAura) -> f64 {
    flex::float(&aura.value)
        .ok()
        .filter(|n| n.is_finite())
        .unwrap_or(1.0)
}

fn active(list: Option<&Auras>) -> impl Iterator<Item = &AppliedAura> {
    list.into_iter()
        .flat_map(|auras| &auras.applied)
        .filter(|a| !a.ended)
}

fn applied(list: Option<&Auras>, now: Instant) -> Value {
    let wall = unix_now();
    let rows = active(list).map(|a| {
        let mut row = json!({"nam":a.name, "val":value(a), "cat":a.category, "persist":a.persistent,
               "icon":a.icon, "dur":a.duration, "t":a.timing});
        if !a.timing.is_empty() {
            row["ts"] = (wall
                .saturating_sub(now.saturating_duration_since(a.applied_at))
                .as_millis() as u64)
                .into();
        }
        if !a.caster.is_empty() {
            row["cLeaf"] = "cycle_".into();
        }
        row
    });
    Value::String(Json::Array(rows.collect()).to_string())
}

fn player_row(p: &mira_protocol::state::world::Player) -> Json {
    let (x, y) = p.position.unwrap_or_default();
    json!({"uoName":p.name, "entID":p.id, "strFrame":p.cell, "strPad":p.pad, "tx":x, "ty":y,
                       "afk":p.afk, "intLevel":p.level.unwrap_or_default(), "intHP":p.vitals.hp.unwrap_or_default(),
                       "intHPMax":p.vitals.max_hp.unwrap_or_default(), "intMP":p.vitals.mp.unwrap_or_default(),
                       "intState":p.vitals.state.unwrap_or_default()})
}

fn game_object(world: &World, path: &str) -> Option<Value> {
    let me = world.me();
    let character = &world.character;
    let value = match path {
        paths::CELL => json!(me.map(|me| &me.cell)),
        paths::PAD => json!(me.map(|me| &me.pad)),
        paths::PLAYER_ID => json!(world.player_id()),
        paths::CHARACTER_ID => json!(world.char_id()),
        paths::PLAYER_NAME => json!(me.map(|me| &me.name)),
        paths::ROOM_ID => json!(world.area()),
        paths::GUILD => json!(character.guild),
        paths::MEMBERSHIP_DAYS => json!(character.membership_days),
        paths::AQ_UPGRADE => json!(character.aq_upgrade),
        paths::EXPERIENCE => json!(character.experience),
        paths::EXPERIENCE_TO_LEVEL => json!(character.experience_to_level),
        paths::HEALTH => json!(me.and_then(|me| me.vitals.hp)),
        paths::MAX_HEALTH => json!(me.and_then(|me| me.vitals.max_hp)),
        paths::MANA => json!(me.and_then(|me| me.vitals.mp)),
        paths::MAX_MANA => json!(me.and_then(|me| me.vitals.max_mp)),
        paths::LEVEL | paths::CHARACTER_LEVEL => json!(me.and_then(|me| me.level)),
        paths::GOLD => json!(character.gold),
        paths::COINS => json!(character.coins),
        paths::CLASS_RANK => json!(character.rank),
        paths::AFK => json!(me.map(|me| me.afk)),
        paths::POSITION_X => json!(me.and_then(|me| world.position(me)).map(|(x, _)| x)),
        paths::POSITION_Y => json!(me.and_then(|me| world.position(me)).map(|(_, y)| y)),
        paths::PLAYER_COUNT => json!(world.players().count()),
        paths::PLAYER_NAMES => Json::Array(world.players().map(|p| json!(p.name)).collect()),
        paths::PLAYERS => Json::Object(
            world
                .players()
                .map(|p| (p.name.clone(), player_row(p)))
                .collect(),
        ),
        paths::STATS => return Some(Value::String(character.stats.to_string())),
        paths::ACTIVE_SKILLS => {
            let slots: Vec<_> = character
                .skills
                .iter()
                .flatten()
                .map(|skill| &skill.wire)
                .collect();
            return Some(Value::String(serde_json::to_string(&slots).ok()?));
        }
        _ => return None,
    };
    Some(Value::String(value.to_string()))
}

pub(super) fn read(world: &World, callback: &str, args: &[Value], now: Instant) -> Option<Value> {
    let me = world.me();
    let first = args.first().unwrap_or(&Value::Null);
    let subject = || {
        if text(first) == Some("Self") {
            me.map(|me| &me.auras)
        } else {
            world.target().map(|m| &m.auras)
        }
    };
    Some(match callback {
        "flash.getGameObject" => return game_object(world, text(first)?),
        "skua.cellPlayers" => {
            let rows = world
                .players()
                .filter(|p| world.here(&p.cell))
                .map(player_row);
            Value::String(Json::Array(rows.collect()).to_string())
        }
        "skua.availableMonsters" | "skua.currentMonsters" | "skua.getMonsters" => {
            let rows = world
                .monsters()
                .iter()
                .filter(|m| callback == "skua.getMonsters" || world.here(&m.cell))
                .map(monster_row);
            Value::String(Json::Array(rows.collect()).to_string())
        }
        "skua.getTargetMonster" => Value::String(
            world
                .target()
                .map_or_else(|| "{}".into(), |m| monster_row(m).to_string()),
        ),
        "skua.monsterSpawnReady" => Value::Bool(
            !world.playing()
                || world.monsters().iter().any(|m| {
                    m.alive()
                        && world.here(&m.cell)
                        && match first {
                            Value::Null => true,
                            Value::String(name) => same_name(name, &m.definition.name),
                            Value::Number(id) => {
                                *id == m.id.0 as f64 || *id == m.definition.id.0 as f64
                            }
                            _ => false,
                        }
                }),
        ),
        "skua.selfAuras" => applied(me.map(|me| &me.auras), now),
        "skua.targetAuras" => applied(world.target().map(|m| &m.auras), now),
        "skua.GetPlayerAura" => applied(world.player_named(text(first)?).map(|p| &p.auras), now),
        "skua.GetMonsterAuraByID" | "skua.GetMonsterAuraByName" => {
            let monster = if callback == "skua.GetMonsterAuraByID" {
                world.monster(MonMapId(integer(first)?))
            } else {
                let name = text(first)?;
                world
                    .monsters()
                    .iter()
                    .rev()
                    .find(|m| same_name(name, &m.definition.name))
            };
            match monster {
                Some(m) => applied(Some(&m.auras), now),
                None => Value::String("Error: Couldn't get Monster Object Tree".into()),
            }
        }
        "skua.getAuraStacks" | "skua.GetAuraRuleStacks" | "skua.GetAurasValue" => {
            let auras = subject();
            let name = text(args.get(1)?).unwrap_or_default();
            let mut stacks = auras
                .into_iter()
                .flat_map(|a| a.visible(now))
                .filter(|a| same_name(&a.name, name))
                .map(|a| a.stacks);
            let mut values = active(auras)
                .filter(|a| same_name(&a.name, name))
                .map(value);
            match callback {
                "skua.getAuraStacks" => Value::Number(f64::from(stacks.next().unwrap_or_default())),
                "skua.GetAurasValue" => {
                    Value::Number(values.next().unwrap_or(if auras.is_some() {
                        444.0
                    } else {
                        442.0
                    }))
                }
                _ => Value::String(
                    f64::from(stacks.max().unwrap_or_default())
                        .max(values.sum())
                        .to_string(),
                ),
            }
        }
        "skua.GetAuraSnapshots" => {
            let rows = subject().into_iter().flat_map(|a| a.visible(now)).map(|a| {
                let remaining = a.expires.map_or(0.0, |end| end.saturating_duration_since(now).as_secs_f64());
                json!({"nam":a.name, "n":a.stacks, "dur":a.duration, "seq":a.seq, "remaining":remaining, "persist":a.persistent, "icon":a.icon, "desc":a.description})
            });
            Value::String(Json::Array(rows.collect()).to_string())
        }
        "skua.hasActiveAura" | "skua.HasAnyActiveAura" => {
            let names = args.get(1)?;
            let active = active(subject()).any(|a| match names {
                Value::List(list) => list
                    .iter()
                    .filter_map(text)
                    .any(|name| same_name(&a.name, name)),
                Value::String(names) => names.split(',').any(|name| same_name(&a.name, name)),
                _ => false,
            });
            if callback == "skua.hasActiveAura" {
                Value::Bool(active)
            } else {
                Value::String(active.to_string())
            }
        }
        _ => return None,
    })
}
