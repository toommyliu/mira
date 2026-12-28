use std::collections::BTreeMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mira_lite::{Auras, CombatState, ItemId, Jump, Pool, QuestId, World, inventory};
use serde_json::{Map, Value as Json, json};

use super::LiteState;
use super::dispatch::{
    auras_to_skua_json, bool_arg, can_use_skill, cell_pads, current_target, has_avatar,
    house_used_slots, int_arg, inventory_used_slots, item_to_wire_json, monster_to_wire_json,
    opt_int_arg, opt_num_arg, opt_str_arg, pool_of_item_json, pool_str_from_json,
    quest_to_wire_json, readiness, shop_to_wire_json, str_arg, temp_to_wire_json,
};
use super::rows::{combat_state_code, find_drop, same_name};
use crate::bridge::{self, BridgeError, Value};

const UNAVAILABLE: f64 = 442.0;
const NOT_APPLIED: f64 = 444.0;
const NO_MONSTER: &str = "Error: Couldn't get Monster Object Tree";

pub(super) fn call(
    state: &mut LiteState,
    callback: &'static str,
    args: &[Value],
) -> Result<Value, BridgeError> {
    if callback.starts_with("flash.") {
        return flash_call(state, callback, args);
    }
    skua_call(state, callback, args)
}

fn flash_call(
    state: &mut LiteState,
    callback: &'static str,
    args: &[Value],
) -> Result<Value, BridgeError> {
    Ok(match callback {
        "flash.setServerPacketLines" => {
            state.server_packet_lines = bool_arg(args, 0);
            Value::Undefined
        }
        "flash.getConnMcText" => state
            .auth
            .conn_mc_text()
            .map_or(Value::Null, |text| Value::String(text.to_owned())),
        "flash.hideConnMc" => {
            state.auth.hide_conn_mc();
            Value::Undefined
        }
        "flash.isConnMcBackButtonVisible" => Value::Bool(state.auth.conn_back_button_visible()),
        "flash.sendClientPacket" => {
            let packet = str_arg(args, 0);
            if !packet.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                handle.inject(packet);
            }
            Value::Undefined
        }
        "flash.getGameObject" => {
            let path = str_arg(args, 0);
            resolve_path(state, path)
                .map(|val| Value::String(val.to_string()))
                .unwrap_or(Value::Null)
        }
        "flash.getGameObjectS" => {
            let path = str_arg(args, 0);
            resolve_static_path(state, path)
                .map(|val| Value::String(val.to_string()))
                .unwrap_or(Value::Null)
        }
        "flash.getGameObjectKey" => {
            let path = str_arg(args, 0);
            let key = str_arg(args, 1);
            let resolved = if key.is_empty() {
                resolve_path(state, path)
            } else {
                resolve_path(state, &format!("{path}.{key}")).or_else(|| {
                    let parent = resolve_path(state, path)?;
                    parent.get(key).cloned().or_else(|| {
                        parent
                            .as_object()?
                            .iter()
                            .find_map(|(k, v)| k.eq_ignore_ascii_case(key).then(|| v.clone()))
                    })
                })
            };
            resolved
                .map(|val| Value::String(val.to_string()))
                .unwrap_or(Value::Null)
        }
        "flash.getArrayObject" => {
            let path = str_arg(args, 0);
            let index = int_arg(args, 1);
            let Some(Json::Array(items)) = resolve_path(state, path) else {
                return Ok(Value::Null);
            };
            usize::try_from(index)
                .ok()
                .and_then(|i| items.get(i))
                .map(|val| Value::String(val.to_string()))
                .unwrap_or(Value::Null)
        }
        "flash.selectArrayObjects" => {
            let path = str_arg(args, 0);
            let selector = str_arg(args, 1);
            let Some(Json::Array(items)) = resolve_path(state, path) else {
                return Ok(Value::String("[]".into()));
            };
            let picked: Vec<Json> = items
                .into_iter()
                .filter_map(|item| item.get(selector).cloned())
                .collect();
            Value::String(Json::Array(picked).to_string())
        }
        "flash.isNull" => {
            let path = str_arg(args, 0);
            Value::Bool(is_null_path(state, path))
        }
        "flash.setGameObject" => {
            let path = str_arg(args, 0);
            let value = args.get(1).cloned().unwrap_or(Value::Null);
            set_path(state, path, bridge::to_json(value));
            Value::Undefined
        }
        "flash.setGameObjectKey" => {
            let path = str_arg(args, 0);
            let key = str_arg(args, 1);
            let value = args.get(2).cloned().unwrap_or(Value::Null);
            let full = if key.is_empty() {
                path.to_owned()
            } else {
                format!("{path}.{key}")
            };
            set_path(state, &full, bridge::to_json(value));
            Value::Undefined
        }
        "flash.setArrayObject" => Value::Undefined,
        "flash.callGameFunction" => {
            let path = str_arg(args, 0);
            call_game_function(state, path, args.get(1..).unwrap_or(&[]))
        }
        "flash.callGameFunction0" => {
            let path = str_arg(args, 0);
            call_game_function(state, path, &[])
        }
        _ => return Err(BridgeError::Unavailable(callback)),
    })
}

fn call_game_function(state: &mut LiteState, path: &str, args: &[Value]) -> Value {
    match path {
        "sfc.sendString" => {
            let packet = str_arg(args, 0);
            if !packet.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                let _ = handle.send_now(packet);
            }
            Value::Null
        }
        "world.isMyHouse" => {
            let is_mine = state.world().is_some_and(|w| {
                let (Some(me), Some(room)) = (&w.me, &w.room) else {
                    return false;
                };
                room.map_name.eq_ignore_ascii_case("house")
                    && room
                        .house_owner
                        .as_deref()
                        .is_some_and(|owner| owner.eq_ignore_ascii_case(&me.name))
            });
            Value::String(is_mine.to_string())
        }
        "world.moveToCell" => {
            let cell = str_arg(args, 0);
            let pad = opt_str_arg(args, 1).unwrap_or("Spawn");
            let client_only = bool_arg(args, 2);
            if !cell.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                handle.jump_now(
                    cell,
                    pad,
                    Jump {
                        client_only,
                        correct_pad: false,
                    },
                );
            }
            Value::Null
        }
        "world.gotoTown" => {
            let map = str_arg(args, 0);
            let cell = opt_str_arg(args, 1).unwrap_or("Enter").to_owned();
            let pad = opt_str_arg(args, 2).unwrap_or("Spawn").to_owned();
            if !map.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                handle.join_now(map, Some((cell, pad)));
            }
            Value::Null
        }
        "world.cancelAutoAttack" => {
            if let Some(handle) = state.auth.handle() {
                handle.disengage();
            }
            Value::Null
        }
        "world.cancelTarget" => {
            if let Some(handle) = state.auth.handle() {
                handle.untarget();
                handle.flush_state();
            }
            Value::Null
        }
        _ => Value::Null,
    }
}

fn set_path(state: &mut LiteState, path: &str, value: Json) {
    match path {
        "world.returnInfo" => {
            state.return_info = (!value.is_null()).then_some(value);
        }
        "world.WALKSPEED" => {
            if let Some(speed) = value.as_f64().filter(|s| s.is_finite() && *s > 0.0)
                && let Some(handle) = state.auth.handle()
            {
                handle.set_walk_speed(speed);
            }
        }
        _ => {}
    }
}

fn is_null_path(state: &mut LiteState, path: &str) -> bool {
    match path {
        "mcLogin.sl.iList" => !state.auth.server_selection_ready(),
        "mcConnDetail.stage" => state.auth.conn_mc_text().is_none(),
        "world.returnInfo" => state.return_info.is_none(),
        "world.map.stage" | "world.myAvatar.pMC.stage" => {
            state.world().is_none_or(|w| !has_avatar(&w))
        }
        _ if path.starts_with("world.map.") => {
            let pad = &path["world.map.".len()..];
            !cell_pads(state).iter().any(|p| p.eq_ignore_ascii_case(pad))
        }
        _ => resolve_path(state, path).is_none_or(|val| val.is_null()),
    }
}

fn resolve_static_path(state: &mut LiteState, path: &str) -> Option<Json> {
    match path {
        "loginInfo.strUsername" => state.auth.credentials().map(|(user, _)| json!(user)),
        "loginInfo.strPassword" => state.auth.credentials().map(|(_, pass)| json!(pass)),
        _ => resolve_path(state, path),
    }
}

fn resolve_path(state: &mut LiteState, path: &str) -> Option<Json> {
    match path {
        "objServerInfo.sName" => state.auth.active_server().map(|name| json!(name)),
        "mcLogin.warning.n" => state.auth.kick_remaining_secs().map(|secs| json!(secs)),
        "sfc.isConnected" => Some(json!(state.auth.is_logged_in())),
        "sfc.myUserName" => state
            .world()
            .and_then(|w| w.me.as_ref().map(|me| json!(me.name))),
        "world.returnInfo" => state.return_info.clone(),
        "world.enhp" => Some(Json::Array(Vec::new())),
        _ => {
            let world = state.world()?;
            resolve_world_path(&world, path)
        }
    }
}

fn resolve_world_path(world: &World, path: &str) -> Option<Json> {
    let now = Instant::now();
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if let Some(action) = path.strip_prefix("world.lock.") {
        let lock = world.action_locks.get(action)?;
        let ts = lock.used.map_or(0, |used| {
            unix_ms.saturating_sub(now.saturating_duration_since(used).as_millis() as u64)
        });
        return Some(json!({
            "ts": ts,
            "cd": lock.cooldown.as_millis() as u64,
        }));
    }
    if let Some(rest) = path.strip_prefix("world.questTree.") {
        let id = rest.parse::<i64>().ok()?;
        let q = world.quests.get(&QuestId(id))?;
        return Some(quest_to_wire_json(q, world));
    }
    match path {
        "world.curRoom" => world.room.as_ref().map(|r| json!(r.area.0)),
        "world.strAreaName" => world.room.as_ref().map(|r| json!(r.name)),
        "world.strMapName" => world.room.as_ref().map(|r| json!(r.map_name)),
        "world.strMapFileName" => world.room.as_ref().map(|r| json!(r.file)),
        "world.strFrame" => world.room.as_ref().map(|r| json!(r.cell)),
        "world.strPad" => world.room.as_ref().map(|r| json!(r.pad)),
        "world.mapEntered" => Some(json!(world.room.is_some())),
        "world.mapLoadInProgress" => Some(json!(false)),
        "world.bitWalk" => Some(json!(world.room.is_some())),
        "world.map.currentLabel" => world.room.as_ref().map(|r| json!(r.cell)),
        "world.map.isPlaying" => Some(json!(false)),
        "world.shopinfo" => world.shop.as_deref().map(shop_to_wire_json),
        "world.questTree" => {
            let map: Map<String, Json> = world
                .quests
                .iter()
                .map(|(id, q)| (id.0.to_string(), quest_to_wire_json(q, world)))
                .collect();
            Some(Json::Object(map))
        }
        "world.myAvatar.items" => Some(Json::Array(
            world
                .inventory
                .iter()
                .filter(|i| i.pool() != Pool::House)
                .map(item_to_wire_json)
                .collect(),
        )),
        "world.myAvatar.tempitems" => Some(Json::Array(
            world.temp.iter().map(temp_to_wire_json).collect(),
        )),
        "world.myAvatar.houseitems" => Some(Json::Array(
            world
                .inventory
                .iter()
                .filter(|i| i.pool() == Pool::House)
                .map(item_to_wire_json)
                .collect(),
        )),
        "world.bankinfo.items" | "world.bankinfo.BankArray" => Some(Json::Array(
            world
                .bank
                .as_deref()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(item_to_wire_json)
                .collect(),
        )),
        "world.myAvatar.objData.intMP" => world.me.as_ref().map(|me| json!(me.mp)),
        "world.myAvatar.objData.intHP" => world.me.as_ref().map(|me| json!(me.hp)),
        "world.myAvatar.objData.intGold" => world.me.as_ref().map(|me| json!(me.gold)),
        "world.myAvatar.objData.intCoins" => world.me.as_ref().map(|me| json!(me.coins)),
        "world.myAvatar.objData.intLevel" => world.me.as_ref().map(|me| json!(me.level)),
        "world.myAvatar.objData.intExp" => world.me.as_ref().map(|me| json!(me.exp)),
        "world.myAvatar.objData.intExpToLevel" => {
            world.me.as_ref().map(|me| json!(me.exp_to_level))
        }
        "world.myAvatar.objData.strUsername" => world.me.as_ref().map(|me| json!(me.name)),
        "world.myAvatar.objData.strClassName" => world.me.as_ref().map(|me| json!(me.class_name)),
        "world.myAvatar.objData.iRank" => world.me.as_ref().map(|me| json!(me.class_rank())),
        "world.myAvatar.objData.iCP" => world.me.as_ref().map(|me| json!(me.class_points)),
        "world.myAvatar.objData.iBagSlots" => world.me.as_ref().map(|me| json!(me.bag_slots)),
        "world.myAvatar.objData.iBankSlots" => world.me.as_ref().map(|me| json!(me.bank_slots)),
        "world.myAvatar.objData.iHouseSlots" => world.me.as_ref().map(|me| json!(me.house_slots)),
        "world.myAvatar.dataLeaf.intHP" => world.me.as_ref().map(|me| json!(me.hp)),
        "world.myAvatar.dataLeaf.intHPMax" => world.me.as_ref().map(|me| json!(me.max_hp)),
        "world.myAvatar.dataLeaf.intMP" => world.me.as_ref().map(|me| json!(me.mp)),
        "world.myAvatar.dataLeaf.intMPMax" => world.me.as_ref().map(|me| json!(me.max_mp)),
        "world.myAvatar.dataLeaf.intState" => world
            .me
            .as_ref()
            .map(|me| json!(combat_state_code(me.state))),
        "world.myAvatar.dataLeaf.strFrame" => world.room.as_ref().map(|r| json!(r.cell)),
        "world.myAvatar.dataLeaf.strPad" => world.room.as_ref().map(|r| json!(r.pad)),
        "world.myAvatar.dataLeaf.afk" => world.me.as_ref().map(|me| json!(me.away)),
        "world.myAvatar.iBankCount" => world.me.as_ref().map(|me| json!(me.bank_count)),
        "world.myAvatar.uid" => world.me.as_ref().map(|me| json!(me.id.0)),
        "world.monsters" => world
            .room
            .as_ref()
            .map(|room| Json::Array(room.monsters.iter().map(monster_to_wire_json).collect())),
        "world.uoTree" => {
            let (Some(me), Some(room)) = (&world.me, &world.room) else {
                return None;
            };
            let mut tree = Map::new();
            tree.insert(
                me.name.to_ascii_lowercase(),
                json!({
                    "uoName": me.name,
                    "strUsername": me.name,
                    "entID": me.id.0,
                    "intHP": me.hp,
                    "intHPMax": me.max_hp,
                    "intMP": me.mp,
                    "intMPMax": me.max_mp,
                    "intLevel": me.level,
                    "intState": combat_state_code(me.state),
                    "strFrame": room.cell,
                    "strPad": room.pad,
                    "tx": room.x,
                    "ty": room.y,
                    "afk": me.away,
                }),
            );
            for p in &room.players {
                tree.insert(
                    p.name.to_ascii_lowercase(),
                    json!({
                        "uoName": p.name,
                        "strUsername": p.name,
                        "entID": p.eid.0,
                        "intHP": p.hp,
                        "intHPMax": p.max_hp,
                        "intMP": p.mp,
                        "intMPMax": p.max_mp,
                        "intLevel": p.level,
                        "intState": combat_state_code(p.state),
                        "strFrame": p.cell.as_deref().unwrap_or(""),
                        "strPad": p.pad.as_deref().unwrap_or(""),
                        "tx": p.x,
                        "ty": p.y,
                        "afk": p.away,
                    }),
                );
            }
            Some(Json::Object(tree))
        }
        "world.monTree" => {
            let room = world.room.as_ref()?;
            let map: Map<String, Json> = room
                .monsters
                .iter()
                .map(|m| (m.id.0.to_string(), monster_to_wire_json(m)))
                .collect();
            Some(Json::Object(map))
        }
        "world.invTree" => {
            let mut map = Map::new();
            for item in world.inventory.iter() {
                map.insert(item.id.0.to_string(), item_to_wire_json(item));
            }
            for item in &world.temp {
                map.insert(item.id.0.to_string(), temp_to_wire_json(item));
            }
            Some(Json::Object(map))
        }
        _ => None,
    }
}

fn skua_call(
    state: &mut LiteState,
    callback: &'static str,
    args: &[Value],
) -> Result<Value, BridgeError> {
    let now = Instant::now();
    Ok(match callback {
        "skua.isLoggedIn" => Value::String(state.auth.is_logged_in().to_string()),
        "skua.mapLoaded" => Value::Bool(
            state.auth.conn_mc_text().is_none() && state.world().is_some_and(|w| w.room.is_some()),
        ),
        "skua.mapTitle" => state
            .world()
            .and_then(|w| w.room.as_ref().map(|r| Value::String(r.name.clone())))
            .unwrap_or(Value::Null),
        "skua.activeQuests" => Value::String(skua_quests(state, false)),
        "skua.completedQuests" => Value::String(skua_quests(state, true)),
        "skua.isKicked" => Value::String(state.auth.is_temporarily_kicked().to_string()),
        "skua.walkTo" => {
            let x = int_arg(args, 0) as i32;
            let y = int_arg(args, 1) as i32;
            let speed = opt_num_arg(args, 2).filter(|s| *s != 8.0 && *s > 0.0);
            if let Some(handle) = state.auth.handle() {
                handle.walk_now(x, y, speed);
            }
            Value::Undefined
        }
        "skua.untargetSelf" => Value::Undefined,
        "skua.attackPlayer" => Value::String("false".into()),
        "skua.rejectExcept" => {
            let whitelist: Vec<String> = str_arg(args, 0)
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(world) = state.world()
                && let Some(handle) = state.auth.handle()
            {
                for drop in &world.drops {
                    let name = drop.info.name.trim().to_ascii_lowercase();
                    if !whitelist.iter().any(|keep| keep == &name) {
                        let _ = handle.reject_drop(drop.id);
                    }
                }
            }
            Value::String("true".into())
        }
        "skua.jumpCorrectRoom" => {
            let cell = str_arg(args, 0);
            let pad = opt_str_arg(args, 1).unwrap_or("Spawn");
            let auto_correct = args.get(2).is_none_or(|v| matches!(v, Value::Bool(true)));
            let client_only = bool_arg(args, 3);
            if !cell.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                handle.jump_now(
                    cell,
                    pad,
                    Jump {
                        client_only,
                        correct_pad: auto_correct,
                    },
                );
            }
            Value::Undefined
        }
        "skua.disableDeathAd" => Value::Undefined,
        "skua.cellPlayers" => Value::String(skua_cell_players(state)),
        "skua.availableMonsters" | "skua.currentMonsters" => {
            Value::String(skua_monsters(state, true))
        }
        "skua.getMonsters" => Value::String(skua_monsters(state, false)),
        "skua.getTargetMonster" => Value::String(
            current_target(state)
                .map_or_else(|| "{}".into(), |m| monster_to_wire_json(&m).to_string()),
        ),
        "skua.hasTarget" => Value::Bool(current_target(state).is_some()),
        "skua.restReady" => Value::Bool(skua_rest_ready(state)),
        "skua.monsterSpawnReady" => Value::Bool(skua_monster_spawn_ready(state, args.first())),
        "skua.questRangeReady" => {
            let start = int_arg(args, 0);
            let end = int_arg(args, 1);
            let initial = int_arg(args, 2) as usize;
            Value::Bool(skua_quest_range_ready(state, start, end, initial))
        }
        "skua.questReady" => {
            let id = QuestId(int_arg(args, 0));
            let in_progress = bool_arg(args, 1);
            Value::Bool(
                !playing(state)
                    || state
                        .world()
                        .is_some_and(|w| w.accepted_quests.contains(&id) == in_progress),
            )
        }
        "skua.dropReady" => {
            let present = bool_arg(args, 1);
            Value::Bool(skua_drop_ready(state, args.first(), present))
        }
        "skua.monsterDeath" => Value::Bool(!playing(state) || current_target(state).is_none()),
        "skua.isPlayerLoaded" => Value::Bool(readiness(state) >= 3),
        "skua.skillTurn" => {
            let ignore_target = bool_arg(args, 0);
            let alive = playing(state);
            if !alive || (!ignore_target && current_target(state).is_none()) || readiness(state) < 3
            {
                return Ok(bridge::from_json(json!({ "alive": alive, "ready": false })));
            }
            let gcd = global_cooldown_ms(state, now);
            let rank = state
                .world()
                .and_then(|w| w.me.as_ref().map(|m| m.class_rank()))
                .unwrap_or(0);
            bridge::from_json(json!({
                "alive": true,
                "ready": true,
                "cooldown": gcd,
                "rank": rank,
            }))
        }
        "skua.canUseSkill" => {
            let index = int_arg(args, 0) as usize;
            let ignore_target = bool_arg(args, 1);
            Value::String(can_use_skill(state, index, ignore_target).to_string())
        }
        "skua.globalCooldownRemaining" => Value::String(global_cooldown_ms(state, now).to_string()),

        "skua.selfAuras" => Value::String(
            state
                .world()
                .and_then(|w| {
                    w.me.as_ref()
                        .map(|me| auras_to_skua_json(&me.auras, now).to_string())
                })
                .unwrap_or_else(|| "[]".into()),
        ),
        "skua.targetAuras" => Value::String(
            current_target(state)
                .map(|mon| auras_to_skua_json(&mon.auras, now).to_string())
                .unwrap_or_else(|| "[]".into()),
        ),
        "skua.hasActiveAura" => {
            let subject = str_arg(args, 0);
            let names: Vec<String> = match args.get(1) {
                Some(Value::List(list)) => list
                    .iter()
                    .filter_map(|v| match v {
                        Value::String(s) => Some(s.to_ascii_lowercase()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let found = subject_auras(state, subject).is_some_and(|auras| {
                auras
                    .live(now)
                    .any(|a| names.iter().any(|n| a.name.eq_ignore_ascii_case(n)))
            });
            Value::Bool(found)
        }
        "skua.getAuraStacks" => {
            let subject = str_arg(args, 0);
            let wanted = str_arg(args, 1);
            let stacks = subject_auras(state, subject)
                .and_then(|auras| {
                    auras
                        .hud(now)
                        .into_iter()
                        .find(|hud| hud.name.eq_ignore_ascii_case(wanted))
                        .map(|hud| hud.stacks)
                })
                .unwrap_or(0);
            Value::Number(f64::from(stacks))
        }
        "skua.GetAuraSnapshots" => {
            let subject = str_arg(args, 0);
            let rows: Vec<Json> = subject_auras(state, subject)
                .map(|auras| {
                    auras
                        .hud(now)
                        .into_iter()
                        .enumerate()
                        .map(|(index, hud)| {
                            let remaining = hud
                                .expires
                                .and_then(|at| at.checked_duration_since(now))
                                .map_or(0.0, |left| left.as_secs_f64());
                            json!({
                                "nam": hud.name,
                                "n": hud.stacks,
                                "dur": hud.duration,
                                "seq": index + 1,
                                "remaining": remaining,
                                "persist": hud.persistent,
                                "icon": hud.icon,
                                "desc": hud.description,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Value::String(Json::Array(rows).to_string())
        }
        "skua.GetAuraRuleStacks" => {
            let subject = str_arg(args, 0);
            let wanted = str_arg(args, 1);
            let value = subject_auras(state, subject).map_or(0.0, |auras| {
                let sum: f64 = auras
                    .live(now)
                    .filter(|a| a.name.eq_ignore_ascii_case(wanted))
                    .map(|a| a.value.as_ref().and_then(|v| v.as_f64()).unwrap_or(1.0))
                    .sum();
                let hud = auras
                    .hud(now)
                    .into_iter()
                    .filter(|h| h.name.eq_ignore_ascii_case(wanted))
                    .map(|h| f64::from(h.stacks))
                    .fold(0.0_f64, f64::max);
                sum.max(hud)
            });
            Value::String(value.to_string())
        }
        "skua.HasAnyActiveAura" => {
            let subject = str_arg(args, 0);
            let wanted: Vec<&str> = str_arg(args, 1)
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            let has = subject_auras(state, subject).is_some_and(|auras| {
                auras
                    .live(now)
                    .any(|a| wanted.iter().any(|w| a.name.eq_ignore_ascii_case(w)))
            });
            Value::String(has.to_string())
        }
        "skua.GetPlayerAura" => {
            let player_name = str_arg(args, 0);
            let json = state
                .world()
                .and_then(|w| {
                    if let Some(me) = &w.me
                        && me.name.eq_ignore_ascii_case(player_name)
                    {
                        return Some(auras_to_skua_json(&me.auras, now).to_string());
                    }
                    w.room
                        .as_ref()?
                        .players
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(player_name))
                        .map(|p| auras_to_skua_json(&p.auras, now).to_string())
                })
                .unwrap_or_else(|| "[]".into());
            Value::String(json)
        }
        "skua.GetMonsterAuraByName" => {
            let wanted = str_arg(args, 0);
            let text = state
                .world()
                .and_then(|w| {
                    w.room
                        .as_ref()?
                        .monsters
                        .iter()
                        .rev()
                        .find(|m| m.name.eq_ignore_ascii_case(wanted))
                        .map(|m| auras_to_skua_json(&m.auras, now).to_string())
                })
                .unwrap_or_else(|| NO_MONSTER.into());
            Value::String(text)
        }
        "skua.GetMonsterAuraByID" => {
            let mon_id = int_arg(args, 0);
            let text = state
                .world()
                .and_then(|w| {
                    w.room
                        .as_ref()?
                        .monsters
                        .iter()
                        .find(|m| m.id.0 == mon_id)
                        .map(|m| auras_to_skua_json(&m.auras, now).to_string())
                })
                .unwrap_or_else(|| NO_MONSTER.into());
            Value::String(text)
        }
        "skua.GetAurasValue" => {
            let subject = str_arg(args, 0);
            let wanted = str_arg(args, 1);
            let Some(auras) = subject_auras(state, subject) else {
                return Ok(Value::Number(UNAVAILABLE));
            };
            let value = auras
                .live(now)
                .find(|a| a.name.eq_ignore_ascii_case(wanted))
                .map_or(NOT_APPLIED, |a| {
                    a.value.as_ref().and_then(|v| v.as_f64()).unwrap_or(1.0)
                });
            Value::Number(value)
        }

        "skua.hasInventoryCategories" => Value::String("true".into()),
        "skua.inventoryBagUsedSlots" => Value::Number(inventory_used_slots(state, "bag") as f64),
        "skua.inventoryMiscSlots" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| f64::from(me.bag_slots)))
                .unwrap_or(0.0),
        ),
        "skua.inventoryMiscUsedSlots" => Value::Number(inventory_used_slots(state, "misc") as f64),
        "skua.freeSlots" => {
            let kind = str_arg(args, 0);
            let free = match (kind, state.world().filter(|w| has_avatar(w))) {
                ("bag", Some(w)) => w.me.as_ref().map_or(0, |me| {
                    (me.bag_slots as usize).saturating_sub(inventory_used_slots(state, "bag"))
                }),
                ("misc", Some(w)) => w.me.as_ref().map_or(0, |me| {
                    (me.bag_slots as usize).saturating_sub(inventory_used_slots(state, "misc"))
                }),
                ("bank", Some(w)) => {
                    w.me.as_ref()
                        .map_or(0, |me| me.bank_slots.saturating_sub(me.bank_count) as usize)
                }
                ("house", Some(w)) => w.me.as_ref().map_or(0, |me| {
                    (me.house_slots as usize).saturating_sub(house_used_slots(state))
                }),
                _ => 0,
            };
            Value::Number(free as f64)
        }
        "skua.isFavoriteItem" => Value::String("false".into()),
        "skua.inventoryPool" => {
            let pool = serde_json::from_str::<Json>(str_arg(args, 0))
                .map(|v| pool_str_from_json(&v))
                .unwrap_or("bag");
            Value::String(pool.into())
        }
        "skua.inventoryHasSpaceFor" => {
            let ok = skua_inventory_has_space(
                state,
                str_arg(args, 0),
                opt_int_arg(args, 1).unwrap_or(1),
                bool_arg(args, 2),
                opt_str_arg(args, 3),
            );
            Value::String(ok.to_string())
        }
        "skua.getUnmetPurchaseRequirements" => Value::String(skua_unmet_purchase(
            state,
            int_arg(args, 0),
            opt_int_arg(args, 1).unwrap_or(-1),
            opt_int_arg(args, 2).unwrap_or(-1),
        )),
        "skua.currentClassCandidates" => skua_current_class_candidates(state),
        "skua.hasItem" => {
            let name = str_arg(args, 0);
            let qty = int_arg(args, 1).max(0) as u32;
            let temporary = bool_arg(args, 2);
            Value::Bool(state.world().is_some_and(|w| {
                if temporary {
                    w.temp
                        .iter()
                        .any(|i| same_name(&i.info.name, name) && i.qty >= qty)
                } else {
                    w.inventory
                        .iter()
                        .filter(|i| i.pool() != Pool::House)
                        .any(|i| {
                            same_name(&i.info.name, name)
                                && (i.qty >= qty || i.info.kind.eq_ignore_ascii_case("Class"))
                        })
                }
            }))
        }
        "skua.houseItemStacks" => {
            let name = str_arg(args, 0);
            let stacks: Vec<Json> = state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| {
                    w.inventory
                        .iter()
                        .filter(|i| i.pool() == Pool::House && same_name(&i.info.name, name))
                        .map(|i| json!({ "iQty": i.qty, "sType": i.info.kind }))
                        .collect()
                })
                .unwrap_or_default();
            Value::String(Json::Array(stacks).to_string())
        }
        "skua.findItemsByName" => {
            let path = str_arg(args, 0);
            let wanted = str_arg(args, 1).to_ascii_lowercase();
            Value::String(skua_find_items(state, path, |item| {
                item.get("sName")
                    .and_then(Json::as_str)
                    .is_some_and(|name| name.to_ascii_lowercase().contains(&wanted))
            }))
        }
        "skua.findItemsById" => {
            let path = str_arg(args, 0);
            let id = int_arg(args, 1);
            Value::String(skua_find_items(state, path, |item| {
                item.get("ItemID").and_then(Json::as_i64) == Some(id)
            }))
        }
        "skua.findAddedItem" => {
            let id = int_arg(args, 0);
            Value::String(skua_find_added_item(state, id))
        }
        _ => return Err(BridgeError::Unavailable(callback)),
    })
}

fn playing(state: &LiteState) -> bool {
    state.world().is_some_and(|w| {
        has_avatar(&w)
            && w.me
                .as_ref()
                .is_some_and(|me| matches!(me.state, CombatState::Idle | CombatState::InCombat))
    })
}

fn global_cooldown_ms(state: &LiteState, now: Instant) -> i32 {
    state
        .world()
        .and_then(|w| w.global_cooldown)
        .and_then(|at| at.checked_duration_since(now))
        .map_or(0, |left| left.as_millis().min(i32::MAX as u128) as i32)
}

fn subject_auras(state: &LiteState, subject: &str) -> Option<Auras> {
    if subject == "Self" {
        return state.world()?.me.as_ref().map(|me| me.auras.clone());
    }
    current_target(state).map(|mon| mon.auras)
}

fn skua_quests(state: &LiteState, completed_only: bool) -> String {
    let Some(world) = state.world() else {
        return "[]".into();
    };
    let rows: Vec<Json> = world
        .accepted_quests
        .iter()
        .filter_map(|id| world.quests.get(id))
        .filter_map(|q| {
            let wire = quest_to_wire_json(q, &world);
            if completed_only && wire.get("status").and_then(Json::as_str) != Some("c") {
                return None;
            }
            Some(wire)
        })
        .collect();
    Json::Array(rows).to_string()
}

fn skua_cell_players(state: &LiteState) -> String {
    let Some(world) = state.world() else {
        return "null".into();
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return "null".into();
    };
    let mut rows = vec![json!({
        "uoName": me.name,
        "intHP": me.hp,
        "intHPMax": me.max_hp,
        "intMP": me.mp,
        "afk": me.away,
        "entID": me.id.0,
        "intLevel": me.level,
        "strFrame": room.cell,
        "strPad": room.pad,
        "tx": room.x,
        "ty": room.y,
        "intState": combat_state_code(me.state),
    })];
    for p in &room.players {
        if p.cell.as_deref() == Some(room.cell.as_str()) {
            rows.push(json!({
                "uoName": p.name,
                "intHP": p.hp,
                "intHPMax": p.max_hp,
                "intMP": p.mp,
                "afk": p.away,
                "entID": p.eid.0,
                "intLevel": p.level,
                "strFrame": room.cell,
                "strPad": p.pad.as_deref().unwrap_or(""),
                "tx": p.x,
                "ty": p.y,
                "intState": combat_state_code(p.state),
            }));
        }
    }
    Json::Array(rows).to_string()
}

fn skua_monsters(state: &LiteState, cell_only: bool) -> String {
    let Some(world) = state.world() else {
        return "[]".into();
    };
    let Some(room) = &world.room else {
        return "[]".into();
    };
    let rows: Vec<Json> = room
        .monsters
        .iter()
        .filter(|m| !cell_only || m.cell.eq_ignore_ascii_case(&room.cell))
        .map(monster_to_wire_json)
        .collect();
    Json::Array(rows).to_string()
}

fn skua_rest_ready(state: &LiteState) -> bool {
    if !playing(state) {
        return true;
    }
    state
        .world()
        .and_then(|w| {
            w.me.as_ref()
                .map(|me| me.hp >= me.max_hp && me.mp >= me.max_mp)
        })
        .unwrap_or(true)
}

fn skua_monster_spawn_ready(state: &LiteState, query: Option<&Value>) -> bool {
    if !playing(state) {
        return true;
    }
    let Some(world) = state.world() else {
        return false;
    };
    let Some(room) = &world.room else {
        return false;
    };
    room.monsters
        .iter()
        .filter(|m| m.cell.eq_ignore_ascii_case(&room.cell) && m.alive())
        .any(|m| match query {
            None | Some(Value::Null | Value::Undefined) => true,
            Some(Value::String(name)) => name == "*" || same_name(&m.name, name),
            Some(Value::Number(n)) if n.is_finite() => {
                let id = *n as i64;
                m.mon_id.0 == id || m.id.0 == id
            }
            _ => false,
        })
}

fn skua_quest_range_ready(state: &LiteState, start: i64, end: i64, initial: usize) -> bool {
    if !playing(state) {
        return true;
    }
    let Some(world) = state.world() else {
        return false;
    };
    world.quests.len() > initial || world.quests.keys().any(|id| id.0 >= start && id.0 <= end)
}

fn skua_drop_ready(state: &LiteState, query: Option<&Value>, present: bool) -> bool {
    if !playing(state) {
        return true;
    }
    let Some(query) = query.filter(|v| !matches!(v, Value::Null | Value::Undefined)) else {
        return !present;
    };
    let selector = match query {
        Value::String(s) if s == "*" => Value::Null,
        Value::String(name) => {
            let mut map = BTreeMap::new();
            map.insert("name".into(), Value::String(name.clone()));
            Value::Object(map)
        }
        Value::Number(id) => {
            let mut map = BTreeMap::new();
            map.insert("itemId".into(), Value::Number(*id));
            Value::Object(map)
        }
        _ => Value::Null,
    };
    let has = state
        .world()
        .is_some_and(|w| find_drop(&w.drops, &selector).is_some());
    has == present
}

fn skua_inventory_has_space(
    state: &LiteState,
    item_json: &str,
    _qty: i64,
    _purchase: bool,
    outgoing_json: Option<&str>,
) -> bool {
    let Ok(item) = serde_json::from_str::<Json>(item_json) else {
        return false;
    };
    let Some(world) = state.world() else {
        return false;
    };
    let Some(me) = &world.me else {
        return false;
    };
    let id = ItemId(item.get("ItemID").and_then(Json::as_i64).unwrap_or(0));
    let pool = pool_of_item_json(&item);
    let freed = outgoing_json
        .and_then(|raw| serde_json::from_str::<Json>(raw).ok())
        .map_or(0, |out| usize::from(pool_of_item_json(&out) == pool));
    !inventory::no_room(&world.inventory, id, pool, me, freed)
}

fn skua_unmet_purchase(state: &LiteState, item_id: i64, shop_item_id: i64, qty: i64) -> String {
    let Some(world) = state.world() else {
        return json!(["Item is not in the loaded shop."]).to_string();
    };
    let (Some(me), Some(shop)) = (&world.me, world.shop.as_deref()) else {
        return json!(["Item is not in the loaded shop."]).to_string();
    };
    let Some(item) = shop
        .items
        .iter()
        .find(|i| i.id.0 == item_id && (shop_item_id == -1 || i.listing.0 == shop_item_id))
    else {
        return json!(["Item is not in the loaded shop."]).to_string();
    };
    if qty != -1 && qty <= 0 {
        return json!(["Purchase quantity must be positive."]).to_string();
    }
    let mut missing = Vec::new();
    if item.quest_locked(me) {
        missing.push("Quest requirement not met.".to_owned());
    }
    let batches = if qty <= 0 {
        1u64
    } else {
        (qty as u64 / u64::from(item.qty.max(1))).max(1)
    };
    let mut costs: BTreeMap<i64, (String, u64)> = BTreeMap::new();
    for part in &item.merge {
        let entry = costs
            .entry(part.id.0)
            .or_insert_with(|| (part.name.clone(), 0));
        entry.1 = entry.1.saturating_add(u64::from(part.qty));
        if !part.name.is_empty() {
            entry.0 = part.name.clone();
        }
    }
    if item.token > 0 && item.token_qty > 0 {
        let entry = costs
            .entry(item.token)
            .or_insert_with(|| (item.token_name.clone(), 0));
        entry.1 = entry.1.saturating_add(u64::from(item.token_qty));
        if !item.token_name.is_empty() {
            entry.0 = item.token_name.clone();
        }
    }
    for (id, (name, per_batch)) in costs {
        let owned = world.held().qty(ItemId(id)).map_or(0, u64::from);
        let needed = per_batch.saturating_mul(batches);
        if needed > owned {
            let shortage = needed - owned;
            let label = if name.is_empty() {
                format!("Item #{id}")
            } else {
                name
            };
            missing.push(format!("Missing {shortage} x {label} in inventory."));
        }
    }
    json!(missing).to_string()
}

fn skua_current_class_candidates(state: &LiteState) -> Value {
    if !playing(state) {
        return Value::Null;
    }
    let Some(world) = state.world() else {
        return Value::Null;
    };
    let candidates: Vec<Json> = world
        .inventory
        .iter()
        .filter(|item| item.equipped && item.info.kind.eq_ignore_ascii_case("Class"))
        .map(item_to_wire_json)
        .collect();
    if candidates.is_empty() {
        Value::Null
    } else {
        Value::String(Json::Array(candidates).to_string())
    }
}

fn skua_find_items(state: &LiteState, path: &str, matches: impl Fn(&Json) -> bool) -> String {
    let Some(world) = state.world() else {
        return "[]".into();
    };
    let Some(Json::Array(items)) = resolve_world_path(&world, path) else {
        return "[]".into();
    };
    let found: Vec<Json> = items.into_iter().filter(matches).collect();
    Json::Array(found).to_string()
}

fn skua_find_added_item(state: &LiteState, item_id: i64) -> String {
    let Some(world) = state.world() else {
        return json!({ "bank": [] }).to_string();
    };
    let inv: Vec<Json> = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House && i.id.0 == item_id)
        .map(item_to_wire_json)
        .collect();
    if !inv.is_empty() {
        return json!({ "inventory": inv }).to_string();
    }
    let temp: Vec<Json> = world
        .temp
        .iter()
        .filter(|i| i.id.0 == item_id)
        .map(temp_to_wire_json)
        .collect();
    if !temp.is_empty() {
        return json!({ "temporary": temp }).to_string();
    }
    let bank: Vec<Json> = world
        .bank
        .as_deref()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|i| i.id.0 == item_id)
        .map(item_to_wire_json)
        .collect();
    json!({ "bank": bank }).to_string()
}
