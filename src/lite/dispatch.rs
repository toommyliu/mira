use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use mira_lite::{
    Aim, BoostKind, CombatState, ItemId, Jump, MapItemId, MonMapId, Phase, Pool, QuestId,
    QuestStatus, Readiness, RewardKind, ShopId, World, combat, inventory, quest, rank,
};
use mira_protocol::packet;
use serde_json::{Map, Value as Json, json};

use super::rows::{
    self, aura_rows, aura_rows_json, combat_state_code, drop_row, faction_row, find_drop,
    find_item, find_shop_item, find_temp_item, identity_fields, item_row, monster_row, player_row,
    quest_max_turn_ins, quest_row, same_name, selector_int, selector_name, self_player_row,
    shop_item_row, shop_row, target_monster_row, temp_item_row, unix_now_ms,
};
use super::{LiteState, skua};
use crate::bridge::{self, BridgeError, Value};

const QUEST_LOAD_SPACING: Duration = Duration::from_millis(1500);
const MAX_SLOT_VALUE: i64 = 35;
const UNEQUIPPABLE_SLOTS: [&str; 2] = ["Weapon", "ar"];
const UNENHANCED_SLOTS: [&str; 4] = ["mi", "co", "pe", "am"];
const SKILL_SLOTS: [&str; 6] = ["aa", "a1", "a2", "a3", "a4", "i1"];

pub(super) fn call(
    state: &mut LiteState,
    callback: &'static str,
    args: Vec<Value>,
) -> Result<Value, BridgeError> {
    if callback.starts_with("skua.") || callback.starts_with("flash.") {
        return skua::call(state, callback, &args);
    }
    if callback.starts_with("extras.") {
        return Ok(Value::Undefined);
    }

    Ok(match callback {
        "auth.isLoggedIn" => Value::Bool(state.auth.is_logged_in()),
        "auth.isTemporarilyKicked" => Value::Bool(state.auth.is_temporarily_kicked()),
        "auth.login" => {
            let username = str_arg(&args, 0).to_owned();
            let password = str_arg(&args, 1).to_owned();
            state.start_login(username, password);
            Value::Undefined
        }
        "auth.logout" => {
            state.logout();
            Value::Undefined
        }
        "auth.getServers" => state.auth.servers(),
        "auth.connectTo" => state.connect_to(str_arg(&args, 0)),

        "player.joinMap" => {
            let map = str_arg(&args, 0);
            if !map.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                let cell = opt_str_arg(&args, 1).unwrap_or("Enter").to_owned();
                let pad = opt_str_arg(&args, 2).unwrap_or("Spawn").to_owned();
                handle.join_now(map, Some((cell, pad)));
            }
            Value::Undefined
        }
        "player.getMap" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.room.as_ref().map(|r| Value::String(r.map_name.clone())))
            .unwrap_or(Value::Null),
        "player.jump" => {
            let cell = str_arg(&args, 0);
            if !cell.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                let pad = opt_str_arg(&args, 1).unwrap_or("Spawn");
                handle.jump_now(cell, pad, Jump::default());
            }
            Value::Undefined
        }
        "player.getCell" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.room.as_ref().map(|r| Value::String(r.cell.clone())))
            .unwrap_or(Value::Null),
        "player.getPad" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.room.as_ref().map(|r| Value::String(r.pad.clone())))
            .unwrap_or(Value::Null),
        "player.getFactions" => state
            .world()
            .filter(|w| has_avatar(w))
            .map(|w| Value::List(w.factions.iter().map(faction_row).collect()))
            .unwrap_or(Value::Null),
        "player.getFaction" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| find_faction(&w, args.first()).map(faction_row))
            .unwrap_or(Value::Null),
        "player.getFactionRank" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| find_faction(&w, args.first()).map(|f| f64::from(f.rank)))
                .unwrap_or(0.0),
        ),
        "player.getFactionRep" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| find_faction(&w, args.first()).map(|f| f64::from(f.rep)))
                .unwrap_or(0.0),
        ),
        "player.hasAvatar" => Value::Bool(state.world().is_some_and(|w| has_avatar(&w))),
        "player.isAlive" => Value::Bool(state.world().is_some_and(|w| {
            has_avatar(&w)
                && w.me
                    .as_ref()
                    .is_some_and(|me| me.hp > 0 && me.state != CombatState::Dead)
        })),
        "player.getAvatarState" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                w.me.as_ref()
                    .map(|me| Value::Number(f64::from(combat_state_code(me.state))))
            })
            .unwrap_or(Value::Null),
        "player.getHp" => me_number(state, |me| f64::from(me.hp)),
        "player.getMaxHp" => me_number(state, |me| f64::from(me.max_hp)),
        "player.getMp" => me_number(state, |me| f64::from(me.mp)),
        "player.getMaxMp" => me_number(state, |me| f64::from(me.max_mp)),
        "player.getLevel" => me_number(state, |me| f64::from(me.level)),
        "player.getGold" => me_number(state, |me| me.gold as f64),
        "player.getAcs" => me_number(state, |me| me.coins as f64),
        "player.isMember" => Value::Bool(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| me.member))
                .unwrap_or(false),
        ),
        "player.isAfk" => Value::Bool(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| me.away))
                .unwrap_or(false),
        ),
        "player.getPosition" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                w.room.as_ref().map(|room| {
                    Value::List(vec![
                        Value::Number(f64::from(room.x)),
                        Value::Number(f64::from(room.y)),
                    ])
                })
            })
            .unwrap_or(Value::Null),
        "player.walkTo" => {
            let x = int_arg(&args, 0) as i32;
            let y = int_arg(&args, 1) as i32;
            let speed = opt_num_arg(&args, 2).filter(|s| s.is_finite() && *s > 0.0);
            if let Some(handle) = state.auth.handle() {
                handle.walk_now(x, y, speed);
            }
            Value::Bool(true)
        }
        "player.isFullyRested" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                w.me.as_ref().map(|me| {
                    Value::Bool(me.max_hp > 0 && me.hp >= me.max_hp && me.mp >= me.max_mp)
                })
            })
            .unwrap_or(Value::Null),
        "player.rest" => {
            let ok = state.world().is_some_and(|w| {
                has_avatar(&w)
                    && w.me
                        .as_ref()
                        .is_some_and(|me| me.state == CombatState::Idle)
            });
            if ok && let Some(handle) = state.auth.handle() {
                handle.send_limited("rest", &packet::rest_request());
                if let Ok(emote) = packet::emote("rest") {
                    let _ = handle.send_now(&emote);
                }
            }
            Value::Bool(ok)
        }
        "player.hasActiveBoost" => {
            let kind = str_arg(&args, 0).to_ascii_lowercase();
            let boost = if kind.contains("gold") {
                Some(BoostKind::Gold)
            } else if kind.contains("xp") {
                Some(BoostKind::Xp)
            } else if kind.contains("rep") {
                Some(BoostKind::Rep)
            } else if kind.contains("class") {
                Some(BoostKind::ClassPoints)
            } else {
                None
            };
            let now = Instant::now();
            Value::Bool(boost.is_some_and(|boost| {
                state.world().is_some_and(|w| {
                    has_avatar(&w)
                        && w.me
                            .as_ref()
                            .is_some_and(|me| !me.boosts.remaining(boost, now).is_zero())
                })
            }))
        }
        "player.hasAura" => {
            let wanted = str_arg(&args, 0);
            let now = Instant::now();
            Value::Bool(state.world().is_some_and(|w| {
                has_avatar(&w)
                    && w.me.as_ref().is_some_and(|me| {
                        me.auras
                            .hud(now)
                            .iter()
                            .any(|hud| same_name(&hud.name, wanted))
                    })
            }))
        }
        "player.getAura" => {
            let wanted = str_arg(&args, 0);
            let now = Instant::now();
            let unix_ms = unix_now_ms();
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    let me = w.me.as_ref()?;
                    aura_rows_json(&me.auras, now, unix_ms)
                        .into_iter()
                        .find(|row| {
                            row.get("name")
                                .and_then(Json::as_str)
                                .is_some_and(|name| same_name(name, wanted))
                        })
                        .map(bridge::from_json)
                })
                .unwrap_or(Value::Null)
        }
        "player.getAuras" => {
            let now = Instant::now();
            let unix_ms = unix_now_ms();
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| aura_rows(&me.auras, now, unix_ms)))
                .unwrap_or_else(|| Value::List(Vec::new()))
        }
        "player.getClassName" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                w.me.as_ref()
                    .map(|me| Value::String(me.class_name.to_ascii_uppercase()))
            })
            .unwrap_or(Value::Null),
        "player.getUserId" => me_number(state, |me| me.id.0 as f64),
        "player.getCharId" => me_number(state, |me| me.char_id as f64),
        "player.getGender" => state
            .world()
            .and_then(|w| {
                w.me.as_ref()
                    .map(|me| Value::String(me.gender.to_ascii_uppercase()))
            })
            .unwrap_or_else(|| Value::String(String::new())),
        "player.getData" => state
            .world()
            .and_then(|w| {
                let me = w.me.as_ref()?;
                let mut map = Map::new();
                identity_fields(me, &mut map);
                Some(bridge::from_json(Json::Object(map)))
            })
            .unwrap_or(Value::Null),
        "player.getReadiness" => Value::Number(f64::from(readiness(state))),
        "player.isInGameAt" => {
            let cell = opt_str_arg(&args, 0);
            Value::Bool(
                readiness(state) >= 2
                    && state.world().is_some_and(|w| {
                        w.room
                            .as_ref()
                            .is_some_and(|room| cell.is_some_and(|wanted| room.cell == wanted))
                    }),
            )
        }
        "player.goToPlayer" => {
            let name = str_arg(&args, 0);
            if name.is_empty() {
                return Ok(Value::Null);
            }
            let local_cell = state.world().and_then(|w| {
                let room = w.room.as_ref()?;
                let me_name = w.me.as_ref().map(|m| m.name.as_str()).unwrap_or("");
                if name.eq_ignore_ascii_case(me_name) {
                    return None;
                }
                room.players
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                    .and_then(|p| p.cell.clone())
            });
            if let Some(handle) = state.auth.handle() {
                if let Some(cell) = &local_cell {
                    let pad = state
                        .world()
                        .and_then(|w| {
                            w.room
                                .as_ref()?
                                .players
                                .iter()
                                .find(|p| p.name.eq_ignore_ascii_case(name))
                                .and_then(|p| p.pad.clone())
                        })
                        .unwrap_or_else(|| "Left".to_owned());
                    handle.jump_now(cell, &pad, Jump::default());
                } else if let Ok(pkt) = packet::goto(&name.to_ascii_lowercase()) {
                    let _ = handle.send_now(&pkt);
                }
            }
            local_cell.map_or(Value::Null, Value::String)
        }

        "players.getAll" => {
            let now = Instant::now();
            let unix_ms = unix_now_ms();
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    let room = w.room.as_ref()?;
                    let me = w.me.as_ref()?;
                    let mut rows = Vec::with_capacity(room.players.len() + 1);
                    rows.push(self_player_row(me, room, now, unix_ms));
                    for peer in &room.players {
                        rows.push(player_row(peer, now, unix_ms));
                    }
                    Some(Value::List(rows))
                })
                .unwrap_or_else(|| Value::List(Vec::new()))
        }
        "players.get" => {
            let name = str_arg(&args, 0);
            let now = Instant::now();
            let unix_ms = unix_now_ms();
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    let room = w.room.as_ref()?;
                    let me = w.me.as_ref()?;
                    if me.name.eq_ignore_ascii_case(name) {
                        return Some(self_player_row(me, room, now, unix_ms));
                    }
                    room.players
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(name))
                        .map(|peer| player_row(peer, now, unix_ms))
                })
                .unwrap_or(Value::Null)
        }

        "world.getAreaId" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.room.as_ref().map(|r| r.area.0 as f64))
                .unwrap_or(0.0),
        ),
        "world.getAreaName" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.room.as_ref().map(|r| Value::String(r.name.clone())))
            .unwrap_or(Value::Null),
        "world.getLocation" => location_value(state, true),
        "world.getJumpChoices" => {
            let include_cells = bool_arg(&args, 0);
            jump_choices(state, include_cells)
        }
        "world.isCellReady" => {
            let cell = str_arg(&args, 0);
            let pad = opt_str_arg(&args, 1);
            Value::Bool(
                readiness(state) >= 2
                    && !cell.is_empty()
                    && state.world().is_some_and(|w| {
                        w.room.as_ref().is_some_and(|room| {
                            room.cell.eq_ignore_ascii_case(cell)
                                && pad.is_none_or(|p| room.pad.eq_ignore_ascii_case(p))
                        })
                    }),
            )
        }
        "world.isActionAvailable" => {
            let action = str_arg(&args, 0);
            let now = Instant::now();
            Value::Bool(action_available(state, action, now))
        }
        "world.isMonsterAvailable" => {
            let id = int_arg(&args, 0);
            Value::Bool(state.world().is_some_and(|w| {
                w.room
                    .as_ref()
                    .and_then(|room| room.monsters.iter().find(|m| m.id.0 == id))
                    .is_some_and(|m| m.alive())
            }))
        }
        "world.getAvailableMonsterMapIds" => {
            let first_only = bool_arg(&args, 0);
            let mut ids = Vec::new();
            if let Some(w) = state.world()
                && let Some(room) = &w.room
            {
                for mon in &room.monsters {
                    if mon.cell == room.cell && mon.alive() {
                        ids.push(Value::Number(mon.id.0 as f64));
                        if first_only {
                            break;
                        }
                    }
                }
            }
            Value::List(ids)
        }
        "world.findMonster" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let here = bool_arg(&args, 1);
            find_monster_value(state, selector, here)
        }
        "world.getMonsters" => {
            let cell = opt_str_arg(&args, 0);
            let query = args.get(1);
            let first_here = opt_str_arg(&args, 2);
            get_monsters_value(state, cell, query, first_here)
        }
        "world.getAvailableMonstersHere" => {
            let first = args.first();
            available_monsters_here(state, first)
        }
        "world.requestMonsterDrops" => {
            let id = int_arg(&args, 0);
            let sent = id > 0
                && state.world().is_some_and(|w| {
                    let Some(room) = &w.room else { return false };
                    let here = room
                        .monsters
                        .iter()
                        .any(|m| m.id.0 == id && m.cell.eq_ignore_ascii_case(&room.cell));
                    if here && let Some(handle) = state.auth.handle() {
                        let _ =
                            handle.send_now(&packet::get_monster_drops(room.area, MonMapId(id)));
                        true
                    } else {
                        false
                    }
                });
            Value::Bool(sent)
        }
        "world.getMonster" => {
            let selector = args.first().unwrap_or(&Value::Null);
            find_monster_value(state, selector, true)
        }
        "world.getCells" => Value::List(
            state
                .world()
                .and_then(|w| {
                    let room = w.room.as_ref()?;
                    if !room.cells.is_empty() {
                        Some(
                            room.cells
                                .iter()
                                .map(|c| Value::String(c.clone()))
                                .collect(),
                        )
                    } else {
                        w.map.as_ref().map(|map| {
                            map.cells
                                .iter()
                                .map(|c| Value::String(c.name.clone()))
                                .collect()
                        })
                    }
                })
                .unwrap_or_default(),
        ),
        "world.getCellPads" => {
            Value::List(cell_pads(state).into_iter().map(Value::String).collect())
        }
        "world.reload" => {
            if let Some(handle) = state.auth.handle() {
                handle.reload_map(None);
            }
            Value::Undefined
        }
        "world.getPendingMapLoad" | "world.retryMapLoad" => Value::Null,
        "world.loadSwf" => {
            let swf = str_arg(&args, 0);
            if !swf.is_empty()
                && let Some(handle) = state.auth.handle()
            {
                handle.reload_map(Some(swf.to_owned()));
            }
            Value::Undefined
        }
        "world.getMapItem" => {
            let id = int_arg(&args, 0);
            if id > 0
                && let Some(w) = state.world()
                && let Some(room) = &w.room
                && let Some(handle) = state.auth.handle()
            {
                handle.send_limited(
                    "getMapItem",
                    &packet::get_map_item(room.area, MapItemId(id)),
                );
            }
            Value::Undefined
        }
        "world.setSpawnPoint" => {
            if let Some(w) = state.world()
                && let Some(room) = &w.room
                && let Some(handle) = state.auth.handle()
            {
                let cell = opt_str_arg(&args, 0).unwrap_or(&room.cell);
                let pad = opt_str_arg(&args, 1).unwrap_or(&room.pad);
                handle.set_spawn_point(cell, pad);
            }
            Value::Undefined
        }

        "combat.hasTarget" => Value::Bool(current_target(state).is_some()),
        "combat.getTarget" => {
            let now = Instant::now();
            let unix_ms = unix_now_ms();
            current_target(state)
                .map(|mon| target_monster_row(&mon, now, unix_ms))
                .unwrap_or(Value::Null)
        }
        "combat.getConsumableSkillItem" => consumable_skill_item(state),
        "combat.useSkill" => {
            let slot_index = parse_skill_index(args.first());
            let selector = args.get(1);
            let force = bool_arg(&args, 2);
            Value::Bool(use_skill(state, slot_index, selector, force))
        }
        "combat.getSkillCooldownRemaining" => {
            let index = int_arg(&args, 0) as usize;
            Value::Number(f64::from(skill_cooldown_remaining_ms(state, index)))
        }
        "combat.canUseSkill" => {
            let index = int_arg(&args, 0) as usize;
            Value::Bool(can_use_skill(state, index, false))
        }
        "combat.engageMonster" => engage_monster(state, &args),
        "combat.getSnapshot" => {
            let player_auras = bool_arg(&args, 0);
            let target_auras = bool_arg(&args, 1);
            let include_allies = bool_arg(&args, 2);
            let skill_mask = int_arg(&args, 3) as u32;
            combat_snapshot(
                state,
                player_auras,
                target_auras,
                include_allies,
                skill_mask,
            )
        }
        "combat.castConsumableOnMonster" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let expected_item_id = int_arg(&args, 1);
            cast_consumable_on_monster(state, selector, expected_item_id)
        }
        "combat.cancelAutoAttack" => {
            if let Some(handle) = state.auth.handle() {
                handle.disengage();
            }
            Value::Undefined
        }
        "combat.cancelTarget" => {
            if let Some(handle) = state.auth.handle() {
                handle.untarget();
                handle.flush_state();
            }
            Value::Undefined
        }
        "combat.attackMonster" => {
            let selector = args.first().unwrap_or(&Value::Null);
            Value::Bool(attack_monster(state, selector))
        }

        "inventory.getItems" => Value::List(
            state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| {
                    w.inventory
                        .iter()
                        .filter(|item| item.pool() != Pool::House)
                        .map(item_row)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "inventory.bestEnhancedItem" => {
            Value::Number(best_enhanced_item(state, args.first()) as f64)
        }
        "inventory.getBoostCandidates" => Value::List(
            state
                .world()
                .map(|w| {
                    boost_candidates(w.inventory.iter().filter(|item| item.pool() != Pool::House))
                })
                .unwrap_or_default(),
        ),
        "inventory.getQuantity" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    let selector = args.first().unwrap_or(&Value::Null);
                    w.inventory
                        .iter()
                        .filter(|item| item.pool() != Pool::House)
                        .find(|item| matches_selector(item, selector))
                        .map(|item| {
                            if item.info.kind == "Class" {
                                1.0
                            } else {
                                f64::from(item.qty)
                            }
                        })
                })
                .unwrap_or(0.0),
        ),
        "inventory.getItem" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                let selector = args.first().unwrap_or(&Value::Null);
                w.inventory
                    .iter()
                    .filter(|item| item.pool() != Pool::House)
                    .find(|item| matches_selector(item, selector))
                    .map(item_row)
            })
            .unwrap_or(Value::Null),
        "inventory.hasItem" => Value::Bool(state.world().is_some_and(|w| {
            has_avatar(&w)
                && w.inventory
                    .iter()
                    .filter(|item| item.pool() != Pool::House)
                    .any(|item| matches_selector(item, args.first().unwrap_or(&Value::Null)))
        })),
        "inventory.isEquipped" => Value::Bool(state.world().is_some_and(|w| {
            has_avatar(&w)
                && w.inventory
                    .iter()
                    .filter(|item| item.pool() != Pool::House)
                    .find(|item| matches_selector(item, args.first().unwrap_or(&Value::Null)))
                    .is_some_and(|item| item.equipped)
        })),
        "inventory.getSlots" => me_number(state, |me| f64::from(me.bag_slots)),
        "inventory.getUsedSlots" => {
            let pool = str_arg(&args, 0);
            Value::Number(inventory_used_slots(state, pool) as f64)
        }
        "inventory.getAvailableSlots" => {
            let pool = str_arg(&args, 0);
            let slots = state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| me.bag_slots as usize))
                .unwrap_or(0);
            let used = inventory_used_slots(state, pool);
            Value::Number(slots.saturating_sub(used) as f64)
        }
        "inventory.equip" => Value::Bool(equip_item(state, args.first().unwrap_or(&Value::Null))),
        "inventory.unequip" => {
            Value::Bool(unequip_item(state, args.first().unwrap_or(&Value::Null)))
        }
        "inventory.use" => Value::Bool(use_item(state, args.first().unwrap_or(&Value::Null))),
        "inventory.wear" => Value::Bool(wear_item(state, args.first().unwrap_or(&Value::Null))),

        "tempInventory.getItems" => Value::List(
            state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| w.temp.iter().map(temp_item_row).collect())
                .unwrap_or_default(),
        ),
        "tempInventory.getQuantity" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    find_temp_item(&w.temp, args.first().unwrap_or(&Value::Null))
                        .map(|item| f64::from(item.qty))
                })
                .unwrap_or(0.0),
        ),
        "tempInventory.getItem" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                find_temp_item(&w.temp, args.first().unwrap_or(&Value::Null)).map(temp_item_row)
            })
            .unwrap_or(Value::Null),

        "house.getItems" => Value::List(
            state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| {
                    w.inventory
                        .iter()
                        .filter(|item| item.pool() == Pool::House)
                        .map(item_row)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "house.getQuantity" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    w.inventory
                        .iter()
                        .filter(|item| item.pool() == Pool::House)
                        .find(|item| matches_selector(item, args.first().unwrap_or(&Value::Null)))
                        .map(|item| f64::from(item.qty))
                })
                .unwrap_or(0.0),
        ),
        "house.getItem" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                w.inventory
                    .iter()
                    .filter(|item| item.pool() == Pool::House)
                    .find(|item| matches_selector(item, args.first().unwrap_or(&Value::Null)))
                    .map(item_row)
            })
            .unwrap_or(Value::Null),
        "house.getSlots" => me_number(state, |me| f64::from(me.house_slots)),
        "house.getUsedSlots" => Value::Number(house_used_slots(state) as f64),
        "house.getAvailableSlots" => {
            let slots = state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| w.me.as_ref().map(|me| me.house_slots as usize))
                .unwrap_or(0);
            Value::Number(slots.saturating_sub(house_used_slots(state)) as f64)
        }

        "bank.getItems" => Value::List(
            state
                .world()
                .and_then(|w| {
                    w.bank
                        .as_ref()
                        .map(|bank| bank.iter().map(item_row).collect())
                })
                .unwrap_or_default(),
        ),
        "bank.getBoostCandidates" => Value::List(
            state
                .world()
                .and_then(|w| w.bank.as_ref().map(|bank| boost_candidates(bank.iter())))
                .unwrap_or_default(),
        ),
        "bank.getItem" => state
            .world()
            .and_then(|w| {
                find_item(w.bank.as_deref()?, args.first().unwrap_or(&Value::Null)).map(item_row)
            })
            .unwrap_or(Value::Null),
        "bank.isLoaded" => Value::Bool(state.world().is_some_and(|w| w.bank.is_some())),
        "bank.loadItems" => {
            if let Some(handle) = state.auth.handle() {
                handle.fetch_bank();
            }
            Value::Undefined
        }
        "bank.getSlots" => me_number(state, |me| f64::from(me.bank_slots)),
        "bank.getUsedSlots" => me_number(state, |me| f64::from(me.bank_count)),
        "bank.getAvailableSlots" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    w.me.as_ref()
                        .map(|me| f64::from(me.bank_slots.saturating_sub(me.bank_count)))
                })
                .unwrap_or(0.0),
        ),
        "bank.deposit" => Value::Bool(bank_deposit(state, args.first().unwrap_or(&Value::Null))),
        "bank.withdraw" => Value::Bool(bank_withdraw(state, args.first().unwrap_or(&Value::Null))),
        "bank.swap" => Value::Bool(bank_swap(
            state,
            args.first().unwrap_or(&Value::Null),
            args.get(1).unwrap_or(&Value::Null),
        )),
        "bank.open" => {
            if let Some(handle) = state.auth.handle() {
                handle.fetch_bank();
            }
            state.bank_open = true;
            Value::Bool(true)
        }
        "bank.isOpen" => {
            Value::Bool(state.bank_open && state.world().is_some_and(|w| has_avatar(&w)))
        }

        "items.locate" => items_locate(state, args.first().unwrap_or(&Value::Null)),
        "items.holdings" => items_holdings(state, args.first()),
        "items.held" => items_held(state, args.first().unwrap_or(&Value::Null)),

        "drops.getItems" => Value::List(
            state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| w.drops.iter().map(drop_row).collect())
                .unwrap_or_default(),
        ),
        "drops.contains" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let min_qty = int_arg(&args, 1).max(0) as u32;
            Value::Bool(state.world().is_some_and(|w| {
                has_avatar(&w)
                    && find_drop(&w.drops, selector).is_some_and(|drop| drop.qty >= min_qty)
            }))
        }
        "drops.getItem" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| find_drop(&w.drops, args.first().unwrap_or(&Value::Null)).map(drop_row))
            .unwrap_or(Value::Null),
        "drops.accept" => {
            Value::Number(accept_drop(state, args.first().unwrap_or(&Value::Null)) as f64)
        }
        "drops.reject" => Value::Bool(reject_drop(state, args.first().unwrap_or(&Value::Null))),
        "drops.toggleUi" => Value::Undefined,
        "drops.isUsingCustomDrops" => Value::Bool(false),

        "quests.get" => {
            let id = QuestId(int_arg(&args, 0));
            state
                .world()
                .and_then(|w| w.quests.get(&id).map(|q| quest_row(q, &w)))
                .unwrap_or(Value::Null)
        }
        "quests.getPresence" => {
            let ids = int_list_arg(args.first());
            let world = state.world();
            Value::List(
                ids.into_iter()
                    .map(|id| {
                        Value::Bool(
                            world
                                .as_ref()
                                .is_some_and(|w| w.quests.contains_key(&QuestId(id))),
                        )
                    })
                    .collect(),
            )
        }
        "quests.getDropNames" => quest_drop_names(state, &args),
        "quests.getEligibility" => quest_eligibility(state, args.first()),
        "quests.getAccepted" => Value::List(
            state
                .world()
                .filter(|w| has_avatar(w))
                .map(|w| {
                    w.accepted_quests
                        .iter()
                        .filter_map(|id| w.quests.get(id).map(|q| quest_row(q, &w)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "quests.getLoaded" => Value::List(
            state
                .world()
                .map(|w| w.quests.values().map(|q| quest_row(q, &w)).collect())
                .unwrap_or_default(),
        ),
        "quests.getHistory" => {
            let id = QuestId(int_arg(&args, 0));
            state
                .world()
                .and_then(|w| {
                    let q = w.quests.get(&id)?;
                    let me = w.me.as_ref()?;
                    let completed =
                        q.slot >= 0 && q.value >= 1 && me.quests.slot_value(q.slot) >= q.value;
                    let on_cooldown = q.period.as_ref().is_some_and(|p| {
                        u32::try_from(p.index)
                            .ok()
                            .and_then(|bit| me.quests.achievement(&p.field, bit))
                            == Some(true)
                    });
                    Some(bridge::from_json(json!({
                        "completed": completed,
                        "onCooldown": on_cooldown,
                    })))
                })
                .unwrap_or(Value::Null)
        }
        "quests.fakeComplete" => {
            Value::Bool(fake_complete_quest(state, QuestId(int_arg(&args, 0))))
        }
        "quests.isInProgress" => {
            let id = QuestId(int_arg(&args, 0));
            Value::Bool(
                state
                    .world()
                    .is_some_and(|w| has_avatar(&w) && w.accepted_quests.contains(&id)),
            )
        }
        "quests.isAvailable" => {
            let id = QuestId(int_arg(&args, 0));
            Value::Bool(state.world().is_some_and(|w| {
                has_avatar(&w)
                    && w.quests
                        .get(&id)
                        .is_some_and(|q| w.quest_status(q) == Some(QuestStatus::Available))
            }))
        }
        "quests.canComplete" => {
            let id = QuestId(int_arg(&args, 0));
            Value::Bool(state.world().is_some_and(|w| {
                has_avatar(&w)
                    && w.accepted_quests.contains(&id)
                    && w.quests
                        .get(&id)
                        .is_some_and(|q| quest_max_turn_ins(q, &w) > 0)
            }))
        }
        "quests.getMaxTurnIns" => {
            let id = QuestId(int_arg(&args, 0));
            Value::Number(
                state
                    .world()
                    .filter(|w| has_avatar(w))
                    .and_then(|w| {
                        w.quests
                            .get(&id)
                            .map(|q| f64::from(quest_max_turn_ins(q, &w)))
                    })
                    .unwrap_or(0.0),
            )
        }
        "quests.load" => {
            let ids_str = str_arg(&args, 0);
            let now = Instant::now();
            if state
                .last_quest_load
                .is_some_and(|at| now.saturating_duration_since(at) < QUEST_LOAD_SPACING)
            {
                return Ok(Value::String("wait".into()));
            }
            let ids: Vec<QuestId> = ids_str
                .split(',')
                .filter_map(|s| s.trim().parse::<i64>().ok().map(QuestId))
                .collect();
            if !ids.is_empty()
                && let Some(w) = state.world()
                && let Some(room) = &w.room
                && let Some(handle) = state.auth.handle()
            {
                state.last_quest_load = Some(now);
                handle.send_limited("getQuests", &packet::get_quests(room.area, &ids));
            }
            Value::String("sent".into())
        }
        "quests.accept" => Value::Bool(accept_quest(state, QuestId(int_arg(&args, 0)))),
        "quests.complete" => {
            let id = QuestId(int_arg(&args, 0));
            let times = int_arg(&args, 1);
            let reward = int_arg(&args, 2);
            Value::Bool(submit_quest(state, id, reward, Some(times)) == "sent")
        }
        "quests.completeMax" => {
            let id = QuestId(int_arg(&args, 0));
            let reward = int_arg(&args, 1);
            Value::String(submit_quest(state, id, reward, None).into())
        }
        "quests.abandon" => {
            let id = QuestId(int_arg(&args, 0));
            let ok = state
                .world()
                .is_some_and(|w| has_avatar(&w) && w.accepted_quests.contains(&id));
            if ok && let Some(handle) = state.auth.handle() {
                let _ = handle.abandon_quest(id);
            }
            Value::Bool(ok)
        }

        "shops.getShop" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.shop.as_deref().map(shop_row))
            .unwrap_or(Value::Null),
        "shops.getItem" => state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| {
                find_shop_item(w.shop.as_deref()?, args.first().unwrap_or(&Value::Null))
                    .map(shop_item_row)
            })
            .unwrap_or(Value::Null),
        "shops.getMaxBuyQuantity" => Value::Number(
            state
                .world()
                .filter(|w| has_avatar(w))
                .and_then(|w| {
                    let me = w.me.as_ref()?;
                    let item =
                        find_shop_item(w.shop.as_deref()?, args.first().unwrap_or(&Value::Null))?;
                    Some(f64::from(item.most_buyable(me, w.held())))
                })
                .unwrap_or(0.0),
        ),
        "shops.isOpen" => {
            let wanted = int_arg(&args, 0);
            Value::Bool(
                state.shop_open
                    && state.world().is_some_and(|w| {
                        has_avatar(&w)
                            && w.shop
                                .as_ref()
                                .is_some_and(|shop| wanted <= 0 || shop.id.0 == wanted)
                    }),
            )
        }
        "shops.close" => {
            let wanted = int_arg(&args, 0);
            let open = state.shop_open
                && state.world().is_some_and(|w| {
                    w.shop
                        .as_ref()
                        .is_some_and(|shop| wanted <= 0 || shop.id.0 == wanted)
                });
            if open {
                state.shop_open = false;
            }
            Value::Bool(open)
        }
        "shops.load" => {
            let shop_id = ShopId(int_arg(&args, 0));
            if let Some(w) = state.world()
                && let Some(room) = &w.room
                && let Some(handle) = state.auth.handle()
            {
                state.shop_open = true;
                handle.send_limited("loadShop", &packet::load_shop(room.area, shop_id));
            }
            Value::Undefined
        }
        "shops.loadHairShop" => {
            let shop_id = ShopId(int_arg(&args, 0));
            if let Some(w) = state.world()
                && let Some(room) = &w.room
                && let Some(handle) = state.auth.handle()
            {
                handle.send_limited("loadHairShop", &packet::load_hair_shop(room.area, shop_id));
            }
            Value::Undefined
        }
        "shops.openArmorCustomizer" => Value::Undefined,
        "shops.canBuyItem" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let qty = opt_int_arg(&args, 1).unwrap_or(1);
            Value::Bool(can_buy_shop_item(state, selector, qty))
        }
        "shops.buy" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let qty = opt_int_arg(&args, 1).unwrap_or(1);
            Value::Bool(buy_shop_item(state, selector, qty))
        }
        "shops.canEnhance" => {
            let selector = args.first().unwrap_or(&Value::Null);
            Value::Bool(can_enhance_item(state, selector))
        }
        "shops.enhance" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let item_id = ItemId(int_arg(&args, 1));
            Value::Bool(enhance_shop_item(state, selector, item_id))
        }
        "shops.sell" => {
            let selector = args.first().unwrap_or(&Value::Null);
            let qty = opt_int_arg(&args, 1).unwrap_or(-1);
            Value::Bool(sell_item(state, selector, qty))
        }

        "outfits.getNames" => Value::List(Vec::new()),
        "outfits.get" => Value::Null,
        "outfits.isEquipped" => {
            let ids = int_list_arg(args.first());
            Value::Bool(state.world().is_some_and(|w| {
                has_avatar(&w)
                    && ids.iter().all(|id| {
                        w.inventory
                            .iter()
                            .any(|item| item.id.0 == *id && item.equipped)
                    })
            }))
        }
        "outfits.equip" | "outfits.wear" => Value::Bool(false),

        "settings.refresh" => {
            let walk_speed = int_arg(&args, 1);
            let provoke = bool_arg(&args, 2);
            if let Some(handle) = state.auth.handle() {
                if walk_speed > 0 {
                    handle.set_walk_speed(walk_speed as f64);
                }
                if provoke {
                    provoke_cell(state);
                }
            }
            Value::Undefined
        }
        "settings.provokeCell" => {
            provoke_cell(state);
            Value::Undefined
        }
        "settings.setWalkSpeed" => {
            let speed = int_arg(&args, 0);
            if speed > 0
                && let Some(handle) = state.auth.handle()
            {
                handle.set_walk_speed(speed as f64);
            }
            Value::Undefined
        }
        "settings.enemyMagnet"
        | "settings.resetCustomGuild"
        | "settings.resetCustomName"
        | "settings.setAdsVisible"
        | "settings.setAnimationsEnabled"
        | "settings.setAuraHudsActive"
        | "settings.setCollisionsEnabled"
        | "settings.setCustomGuild"
        | "settings.setCustomName"
        | "settings.setFrameRate"
        | "settings.setInfiniteRange"
        | "settings.setOtherPlayersVisible"
        | "settings.setPresenting"
        | "settings.setRedacted"
        | "settings.setSkipCutscenes"
        | "settings.setStageFrameRate"
        | "settings.setWorldVisible" => Value::Undefined,

        _ => return Err(BridgeError::Unavailable(callback)),
    })
}

pub(super) fn has_avatar(world: &World) -> bool {
    matches!(world.phase, Phase::Loading { .. } | Phase::Ready)
        && world.me.is_some()
        && world.room.is_some()
}

pub(super) fn readiness(state: &LiteState) -> i32 {
    if !state.auth.is_logged_in() {
        return 0;
    }
    let Some(world) = state.world() else {
        return 0;
    };
    if world.room.is_none() {
        return 1;
    }
    if world.phase == Phase::Ready && world.me.is_some() {
        3
    } else {
        2
    }
}

pub(super) fn cell_pads(state: &LiteState) -> Vec<String> {
    let Some(world) = state.world() else {
        return Vec::new();
    };
    let Some(room) = &world.room else {
        return Vec::new();
    };
    let Some(map) = &world.map else {
        return Vec::new();
    };
    let Some(cell) = map.cell(&room.cell) else {
        return Vec::new();
    };
    cell.pads.iter().map(|pad| pad.name.clone()).collect()
}

pub(super) fn action_available(state: &LiteState, action: &str, now: Instant) -> bool {
    let Some(world) = state.world() else {
        return false;
    };
    let Some(lock) = world.action_locks.get(action) else {
        return true;
    };
    lock.used
        .is_none_or(|used| now.saturating_duration_since(used) >= lock.cooldown)
}

pub(super) fn skill_cooldown_remaining_ms(state: &LiteState, index: usize) -> i32 {
    let Some(slot) = SKILL_SLOTS.get(index) else {
        return 0;
    };
    let Some(world) = state.world() else {
        return 0;
    };
    if !has_avatar(&world) {
        return 0;
    }
    let now = Instant::now();
    let deadline = world
        .skill_timing
        .get(*slot)
        .and_then(|timing| timing.cooldown)
        .into_iter()
        .chain(world.global_cooldown)
        .max();
    deadline
        .and_then(|at| at.checked_duration_since(now))
        .map_or(0, |left| left.as_millis().min(i32::MAX as u128) as i32)
}

pub(super) fn can_use_skill(state: &LiteState, index: usize, ignore_target: bool) -> bool {
    let Some(slot) = SKILL_SLOTS.get(index) else {
        return false;
    };
    let Some(world) = state.world() else {
        return false;
    };
    if !has_avatar(&world) {
        return false;
    }
    let Some(me) = &world.me else {
        return false;
    };
    let Some(skill) = me.skills.iter().find(|s| s.slot == *slot) else {
        return false;
    };
    if world.readiness.get(*slot) != Some(&Readiness::Ready) {
        return false;
    }
    if ignore_target || skill.target != mira_lite::SkillTarget::Hostile {
        return true;
    }
    let Some(target) = current_target(state) else {
        return false;
    };
    skill.details.filter.is_empty() || target.race.eq_ignore_ascii_case(&skill.details.filter)
}

pub(super) fn current_target(state: &LiteState) -> Option<mira_lite::Monster> {
    let world = state.world()?;
    if !has_avatar(&world) {
        return None;
    }
    let room = world.room.as_ref()?;
    let target_id = world.target?;
    room.monsters
        .iter()
        .find(|m| m.id == target_id && m.alive() && m.cell.eq_ignore_ascii_case(&room.cell))
        .cloned()
}

pub(super) fn str_arg(args: &[Value], index: usize) -> &str {
    match args.get(index) {
        Some(Value::String(s)) => s.as_str(),
        _ => "",
    }
}

pub(super) fn opt_str_arg(args: &[Value], index: usize) -> Option<&str> {
    match args.get(index) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    }
}

pub(super) fn int_arg(args: &[Value], index: usize) -> i64 {
    opt_int_arg(args, index).unwrap_or(0)
}

pub(super) fn opt_int_arg(args: &[Value], index: usize) -> Option<i64> {
    match args.get(index) {
        Some(Value::Number(n)) if n.is_finite() => Some(*n as i64),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

pub(super) fn opt_num_arg(args: &[Value], index: usize) -> Option<f64> {
    match args.get(index) {
        Some(Value::Number(n)) if n.is_finite() => Some(*n),
        _ => None,
    }
}

pub(super) fn bool_arg(args: &[Value], index: usize) -> bool {
    matches!(args.get(index), Some(Value::Bool(true)))
}

fn int_list_arg(arg: Option<&Value>) -> Vec<i64> {
    let Some(Value::List(values)) = arg else {
        return Vec::new();
    };
    values
        .iter()
        .filter_map(|v| match v {
            Value::Number(n) if n.is_finite() => Some(*n as i64),
            _ => None,
        })
        .collect()
}

fn me_number(state: &LiteState, read: impl FnOnce(&mira_lite::Me) -> f64) -> Value {
    Value::Number(
        state
            .world()
            .filter(|w| has_avatar(w))
            .and_then(|w| w.me.as_deref().map(read))
            .unwrap_or(0.0),
    )
}

fn find_faction<'a>(world: &'a World, query: Option<&Value>) -> Option<&'a mira_lite::Faction> {
    match query? {
        Value::String(name) => world.factions.iter().find(|f| same_name(&f.name, name)),
        Value::Number(id) if id.is_finite() => {
            let id = *id as i64;
            world.factions.iter().find(|f| f.id.0 == id)
        }
        _ => None,
    }
}

fn location_value(state: &LiteState, include_identity: bool) -> Value {
    let ready = readiness(state);
    if ready == 0 {
        return Value::Null;
    }
    if ready < 3 {
        return Value::Object(BTreeMap::new());
    }
    let Some(world) = state.world() else {
        return Value::Null;
    };
    let Some(room) = &world.room else {
        return Value::Object(BTreeMap::new());
    };
    let mut map = Map::new();
    map.insert("map".into(), json!(room.map_name));
    map.insert("area".into(), json!(room.name));
    map.insert(
        "house".into(),
        if room.map_name.eq_ignore_ascii_case("house") {
            room.house_owner
                .as_ref()
                .map_or(Json::Null, |owner| json!(owner))
        } else {
            Json::Null
        },
    );
    map.insert("cell".into(), json!(room.cell));
    map.insert("pad".into(), json!(room.pad));
    map.insert("label".into(), json!(room.cell));
    if include_identity && let Some(me) = &world.me {
        identity_fields(me, &mut map);
    }
    bridge::from_json(Json::Object(map))
}

fn jump_choices(state: &LiteState, include_cells: bool) -> Value {
    let mut loc = location_value(state, false);
    if let Value::Object(ref mut fields) = loc
        && fields.contains_key("map")
    {
        if include_cells {
            let cells = state
                .world()
                .and_then(|w| {
                    let room = w.room.as_ref()?;
                    if !room.cells.is_empty() {
                        Some(
                            room.cells
                                .iter()
                                .map(|c| Value::String(c.clone()))
                                .collect(),
                        )
                    } else {
                        w.map.as_ref().map(|m| {
                            m.cells
                                .iter()
                                .map(|c| Value::String(c.name.clone()))
                                .collect()
                        })
                    }
                })
                .unwrap_or_default();
            fields.insert("cells".into(), Value::List(cells));
        }
        let pads = cell_pads(state).into_iter().map(Value::String).collect();
        fields.insert("pads".into(), Value::List(pads));
    }
    loc
}

fn find_monster_in_room<'a>(
    room: &'a mira_lite::Room,
    selector: &Value,
    here_only: bool,
) -> Option<&'a mira_lite::Monster> {
    let name = selector_name(selector);
    let wanted_id = selector_int(selector, "monsterMapId");
    if name.is_none() && wanted_id.is_none() {
        return None;
    }
    let mut first = None;
    for mon in &room.monsters {
        if name.is_none() && Some(mon.id.0) != wanted_id {
            continue;
        }
        let local = mon.cell.eq_ignore_ascii_case(&room.cell);
        if !local && (here_only || first.is_some()) {
            continue;
        }
        if let Some(wanted) = name
            && wanted != "*"
            && !same_name(&mon.name, wanted)
        {
            continue;
        }
        if local {
            return Some(mon);
        }
        first = Some(mon);
    }
    first
}

fn find_monster_value(state: &LiteState, selector: &Value, here: bool) -> Value {
    let now = Instant::now();
    let unix_ms = unix_now_ms();
    state
        .world()
        .filter(|w| has_avatar(w))
        .and_then(|w| {
            let room = w.room.as_ref()?;
            find_monster_in_room(room, selector, here).map(|mon| monster_row(mon, now, unix_ms))
        })
        .unwrap_or(Value::Null)
}

fn get_monsters_value(
    state: &LiteState,
    cell: Option<&str>,
    query: Option<&Value>,
    first_here: Option<&str>,
) -> Value {
    let now = Instant::now();
    let unix_ms = unix_now_ms();
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::List(Vec::new());
    };
    let Some(room) = &world.room else {
        return Value::List(Vec::new());
    };
    let by_id = match query {
        Some(Value::Number(n)) if n.is_finite() => Some(*n as i64),
        _ => None,
    };
    let name = match query {
        Some(Value::String(s)) if s != "*" => Some(s.as_str()),
        _ => None,
    };
    let mut rows = Vec::new();
    for mon in &room.monsters {
        if let Some(id) = by_id
            && mon.id.0 != id
        {
            continue;
        }
        if let Some(wanted_cell) = cell
            && !mon.cell.eq_ignore_ascii_case(wanted_cell)
        {
            continue;
        }
        if let Some(wanted_name) = name
            && !same_name(&mon.name, wanted_name)
        {
            continue;
        }
        rows.push(monster_row(mon, now, unix_ms));
        if let Some(here) = first_here
            && mon.cell == here
            && mon.alive()
        {
            break;
        }
    }
    Value::List(rows)
}

fn available_monsters_here(state: &LiteState, first: Option<&Value>) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::List(Vec::new());
    };
    let Some(room) = &world.room else {
        return Value::List(Vec::new());
    };
    let first = first.filter(|v| !matches!(v, Value::Null | Value::Undefined));
    let mut rows = Vec::new();
    for mon in &room.monsters {
        if !mon.alive() || !mon.cell.eq_ignore_ascii_case(&room.cell) {
            continue;
        }
        if let Some(query) = first {
            match query {
                Value::Number(n) if n.is_finite() && *n as i64 == mon.id.0 => {
                    return Value::Number(mon.id.0 as f64);
                }
                Value::Number(_) => continue,
                Value::String(s) if s == "*" || same_name(&mon.name, s) => {
                    return Value::Number(mon.id.0 as f64);
                }
                Value::String(_) => continue,
                _ => {}
            }
        }
        rows.push(bridge::from_json(json!({
            "monMapId": mon.id.0,
            "name": mon.name,
        })));
    }
    Value::List(rows)
}

fn parse_skill_index(arg: Option<&Value>) -> Option<usize> {
    match arg? {
        Value::Number(n) if n.is_finite() && *n >= 0.0 => Some(*n as usize),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn resolve_attackable_monster(state: &LiteState, selector: &Value) -> Option<MonMapId> {
    let world = state.world()?;
    if !has_avatar(&world) {
        return None;
    }
    let room = world.room.as_ref()?;
    let mon = find_monster_in_room(room, selector, true)?;
    mon.alive().then_some(mon.id)
}

fn attack_monster(state: &LiteState, selector: &Value) -> bool {
    let Some(id) = resolve_attackable_monster(state, selector) else {
        return false;
    };
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.attack_now(id);
    true
}

fn use_skill(
    state: &LiteState,
    slot_index: Option<usize>,
    selector: Option<&Value>,
    force: bool,
) -> bool {
    let Some(slot) = slot_index.and_then(|i| SKILL_SLOTS.get(i)) else {
        return false;
    };
    let target = match selector.filter(|v| !matches!(v, Value::Null | Value::Undefined)) {
        Some(selector) => {
            let Some(id) = resolve_attackable_monster(state, selector) else {
                return false;
            };
            Some(Aim::Monster(id))
        }
        None => None,
    };
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.cast_now(slot, target, force).is_some()
}

fn consumable_skill_item(state: &LiteState) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::Null;
    };
    let Some(me) = &world.me else {
        return Value::Null;
    };
    let Some(item_id) = me.item_slot else {
        return Value::Null;
    };
    let ready = world.readiness.get("i1") == Some(&Readiness::Ready);
    bridge::from_json(json!({
        "itemId": item_id.0,
        "ready": ready,
    }))
}

fn cast_consumable_on_monster(state: &LiteState, selector: &Value, expected_item_id: i64) -> Value {
    if expected_item_id <= 0 {
        return Value::Null;
    }
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::Null;
    };
    let Some(me) = &world.me else {
        return Value::Null;
    };
    if me.item_slot != Some(ItemId(expected_item_id)) {
        return Value::Null;
    }
    let Some(mon_id) = resolve_attackable_monster(state, selector) else {
        return Value::Null;
    };
    let Some(handle) = state.auth.handle() else {
        return Value::Null;
    };
    let Some(act_id) = handle.cast_now("i1", Some(Aim::Monster(mon_id)), false) else {
        return Value::Null;
    };
    bridge::from_json(json!({
        "actionId": act_id,
        "itemId": expected_item_id,
        "monsterMapId": mon_id.0,
    }))
}

fn engage_monster(state: &LiteState, args: &[Value]) -> Value {
    let cell = str_arg(args, 0);
    let mon_map_id = int_arg(args, 1);
    let first_attack = bool_arg(args, 2);
    let player_auras = bool_arg(args, 3);
    let target_auras = bool_arg(args, 4);
    let allies = bool_arg(args, 5);
    let skill_mask = int_arg(args, 6) as u32;

    let in_cell = readiness(state) >= 2
        && state
            .world()
            .and_then(|w| w.room.as_ref().map(|r| r.cell == cell))
            .unwrap_or(false);
    if !in_cell {
        return bridge::from_json(json!({ "interrupted": true }));
    }
    let target_matches = current_target(state).is_some_and(|m| m.id.0 == mon_map_id);
    if first_attack || !target_matches {
        let selector = bridge::from_json(json!({ "monsterMapId": mon_map_id }));
        if !attack_monster(state, &selector) {
            return Value::Null;
        }
    }
    combat_snapshot(state, player_auras, target_auras, allies, skill_mask)
}

fn combat_snapshot(
    state: &LiteState,
    player_auras: bool,
    target_auras: bool,
    include_allies: bool,
    skill_mask: u32,
) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::Null;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return Value::Null;
    };
    let now = Instant::now();
    let unix_ms = unix_now_ms();
    let skills: Vec<Json> = (0..SKILL_SLOTS.len())
        .map(|index| {
            if (skill_mask & (1 << index)) == 0 {
                return Json::Null;
            }
            let slot = SKILL_SLOTS[index];
            if !me.skills.iter().any(|s| s.slot == slot) {
                return Json::Null;
            }
            let cd = skill_cooldown_remaining_ms(state, index);
            let castable = can_use_skill(state, index, false)
                || (cd > 0 && !combat::disabled(me, now) && me.state != CombatState::Dead);
            json!({
                "cooldown": cd,
                "castable": castable,
            })
        })
        .collect();
    let target_row = if target_auras {
        current_target(state)
            .map(|mon| json!({ "auras": aura_rows_json(&mon.auras, now, unix_ms) }))
            .unwrap_or(Json::Null)
    } else {
        Json::Null
    };
    let allies = if include_allies {
        Json::Array(
            room.players
                .iter()
                .filter(|p| {
                    p.hp > 0
                        && p.cell
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(&room.cell))
                })
                .map(|p| json!({ "hp": p.hp, "maxHp": p.max_hp }))
                .collect(),
        )
    } else {
        Json::Null
    };
    bridge::from_json(json!({
        "hp": me.hp,
        "maxHp": me.max_hp,
        "mp": me.mp,
        "maxMp": me.max_mp,
        "auras": if player_auras { Json::Array(aura_rows_json(&me.auras, now, unix_ms)) } else { Json::Null },
        "target": target_row,
        "allies": allies,
        "skills": skills,
    }))
}

fn matches_selector(item: &mira_lite::Item, selector: &Value) -> bool {
    if let Some(name) = selector_name(selector) {
        return same_name(&item.info.name, name);
    }
    selector_int(selector, "itemId").is_some_and(|id| item.id.0 == id)
}

fn boost_candidates<'a>(items: impl Iterator<Item = &'a mira_lite::Item>) -> Vec<Value> {
    items
        .filter(|item| item.info.kind.eq_ignore_ascii_case("serveruse"))
        .map(|item| {
            bridge::from_json(json!({
                "itemId": item.id.0,
                "name": item.info.name,
                "quantity": item.qty,
                "category": item.info.kind,
                "link": item.info.link,
            }))
        })
        .collect()
}

fn best_enhanced_item(state: &LiteState, wanted: Option<&Value>) -> i64 {
    let Some(Value::Object(wanted)) = wanted else {
        return 0;
    };
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return 0;
    };
    let mut best_id = 0i64;
    let mut best_level = 0u32;
    for item in world.inventory.iter().filter(|i| i.pool() != Pool::House) {
        let Some(Value::Object(kind)) = wanted.get(&item.info.slot) else {
            continue;
        };
        let Some(enh) = &item.enhancement else {
            continue;
        };
        if enh.id <= 0 {
            continue;
        }
        let pattern_id = kind
            .get("patternId")
            .and_then(|v| match v {
                Value::Number(n) => Some(*n as u32),
                _ => None,
            })
            .unwrap_or(0);
        let proc_id = kind
            .get("procId")
            .and_then(|v| match v {
                Value::Number(n) => Some(*n as u32),
                _ => None,
            })
            .unwrap_or(0);
        if enh.pattern != pattern_id || enh.proc_id != proc_id {
            continue;
        }
        if best_id == 0 || enh.level > best_level {
            best_id = item.id.0;
            best_level = enh.level;
        }
    }
    best_id
}

pub(super) fn inventory_used_slots(state: &LiteState, pool: &str) -> usize {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return 0;
    };
    let wanted = if pool == "misc" {
        Pool::Misc
    } else {
        Pool::Bag
    };
    world
        .inventory
        .iter()
        .filter(|item| item.pool() == wanted)
        .count()
}

pub(super) fn house_used_slots(state: &LiteState) -> usize {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return 0;
    };
    world
        .inventory
        .iter()
        .filter(|item| item.pool() == Pool::House)
        .count()
}

fn equip_item(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return false;
    };
    let Some(item) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, selector))
    else {
        return false;
    };
    let usable = item.info.kind == "Item";
    if (item.equipped && !usable) || me.state != CombatState::Idle {
        return false;
    }
    if item.info.member && !me.member {
        return false;
    }
    if item
        .enhancement
        .as_ref()
        .is_some_and(|enh| enh.level > me.level)
    {
        return false;
    }
    if !usable && !UNENHANCED_SLOTS.contains(&item.info.slot.as_str()) && item.enhancement.is_none()
    {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    if usable {
        let Ok(pkt) = packet::geia(room.area, &item.info.link, &item.info.meta, item.id) else {
            return false;
        };
        let _ = handle.send_now(&pkt);
    } else {
        if !action_available(state, "equipItem", Instant::now()) {
            return false;
        }
        handle.send_limited("equipItem", &packet::equip_item(room.area, item.id));
    }
    true
}

fn unequip_item(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return false;
    };
    let Some(item) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, selector))
    else {
        return false;
    };
    if !item.equipped
        || me.state != CombatState::Idle
        || UNEQUIPPABLE_SLOTS.contains(&item.info.slot.as_str())
    {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    if item.info.kind == "Item" {
        handle.send_limited("unequipItem", &packet::unequip_item(room.area, item.id));
        return true;
    }
    if !action_available(state, "unequipItem", Instant::now()) {
        return false;
    }
    handle.send_limited("unequipItem", &packet::unequip_item(room.area, item.id));
    true
}

fn use_item(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    if world.room.is_none() {
        return false;
    }
    let Some(item) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, selector))
    else {
        return false;
    };
    let server_use = item.info.kind.eq_ignore_ascii_case("serveruse");
    let link = item.info.link.to_ascii_lowercase();
    if !server_use && link != "elixir" && link != "tonic" {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.send_now(&packet::use_item(item.id));
    true
}

fn wear_item(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return false;
    };
    let Some(item) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, selector))
    else {
        return false;
    };
    if item.worn || (item.info.member && !me.member) {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.send_now(&packet::wear_item(room.area, item.id));
    true
}

fn bank_deposit(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return false;
    };
    let Some(item) = find_item(&world.inventory, selector) else {
        return false;
    };
    if item.pool() == Pool::Class || item.equipped {
        return false;
    }
    if !item.info.coins && me.bank_count >= me.bank_slots {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.send_now(&packet::bank_from_inv(
        room.area,
        item.id,
        item.char_item_id,
    ));
    true
}

fn bank_withdraw(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room), Some(bank)) = (&world.me, &world.room, world.bank.as_deref()) else {
        return false;
    };
    let Some(item) = find_item(bank, selector) else {
        return false;
    };
    if inventory::no_room(&world.inventory, item.id, item.pool(), me, 0) {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.send_now(&packet::bank_to_inv(room.area, item.id, item.char_item_id));
    true
}

fn bank_swap(state: &LiteState, inv_selector: &Value, bank_selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(room), Some(bank)) = (&world.me, &world.room, world.bank.as_deref()) else {
        return false;
    };
    let Some(inv) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, inv_selector))
    else {
        return false;
    };
    let Some(banked) = find_item(bank, bank_selector) else {
        return false;
    };
    if inv.pool() == Pool::Class || inv.equipped {
        return false;
    }
    if !inv.info.coins && banked.info.coins && me.bank_count >= me.bank_slots {
        return false;
    }
    let freed = usize::from(inv.pool() == banked.pool());
    if inventory::no_room(&world.inventory, banked.id, banked.pool(), me, freed) {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.send_now(&packet::bank_swap_inv(
        room.area,
        inv.id,
        inv.char_item_id,
        banked.id,
        banked.char_item_id,
    ));
    true
}

fn items_locate(state: &LiteState, selector: &Value) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::Null;
    };
    let qty_of = |item: Option<&mira_lite::Item>| {
        item.map_or(0, |i| if i.info.kind == "Class" { 1 } else { i.qty }) as i64
    };
    let temp = find_temp_item(&world.temp, selector).map_or(0, |i| i.qty) as i64;
    let inv = qty_of(
        world
            .inventory
            .iter()
            .filter(|i| i.pool() != Pool::House)
            .find(|i| matches_selector(i, selector)),
    );
    let house = qty_of(
        world
            .inventory
            .iter()
            .filter(|i| i.pool() == Pool::House)
            .find(|i| matches_selector(i, selector)),
    );
    let bank = match world.bank.as_deref() {
        Some(bank) => qty_of(find_item(bank, selector)),
        None => -1,
    };
    bridge::from_json(json!({
        "temp": temp,
        "inventory": inv,
        "house": house,
        "bank": bank,
    }))
}

fn items_holdings(state: &LiteState, ids_arg: Option<&Value>) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::List(Vec::new());
    };
    let wanted: std::collections::HashSet<i64> = int_list_arg(ids_arg).into_iter().collect();
    let mut rows = Vec::new();
    for item in world.inventory.iter() {
        if wanted.contains(&item.id.0) {
            let is_class = item.info.kind == "Class";
            rows.push(bridge::from_json(json!({
                "itemId": item.id.0,
                "quantity": if is_class { 1 } else { item.qty },
                "bank": false,
                "rank": if is_class { json!(rank::rank(item.qty)) } else { Json::Null },
            })));
        }
    }
    for item in &world.temp {
        if wanted.contains(&item.id.0) {
            rows.push(bridge::from_json(json!({
                "itemId": item.id.0,
                "quantity": item.qty,
                "bank": false,
                "rank": Json::Null,
            })));
        }
    }
    if let Some(bank) = world.bank.as_deref() {
        for item in bank {
            if wanted.contains(&item.id.0) {
                let is_class = item.info.kind == "Class";
                rows.push(bridge::from_json(json!({
                    "itemId": item.id.0,
                    "quantity": if is_class { 1 } else { item.qty },
                    "bank": true,
                    "rank": if is_class { json!(rank::rank(item.qty)) } else { Json::Null },
                })));
            }
        }
    }
    Value::List(rows)
}

fn items_held(state: &LiteState, selector: &Value) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::Null;
    };
    if let Some(item) = find_temp_item(&world.temp, selector) {
        return bridge::from_json(json!({
            "itemId": item.id.0,
            "quantity": item.qty,
            "maxStack": item.info.max_stack,
        }));
    }
    if let Some(item) = find_item(&world.inventory, selector) {
        let qty = if item.info.kind == "Class" {
            1
        } else {
            item.qty
        };
        return bridge::from_json(json!({
            "itemId": item.id.0,
            "quantity": qty,
            "maxStack": item.info.max_stack,
        }));
    }
    bridge::from_json(json!({ "itemId": 0, "quantity": 0, "maxStack": 0 }))
}

fn accept_drop(state: &LiteState, selector: &Value) -> i64 {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return 0;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return 0;
    };
    let (id, pool) = match find_drop(&world.drops, selector) {
        Some(drop) => (drop.id, drop.info.pool()),
        None => {
            let Some(id) = selector_int(selector, "itemId").filter(|id| *id > 0) else {
                return 0;
            };
            (ItemId(id), Pool::Bag)
        }
    };
    if inventory::no_room(&world.inventory, id, pool, me, 0) {
        return 0;
    }
    let Some(handle) = state.auth.handle() else {
        return 0;
    };
    let _ = handle.send_now(&packet::get_drop(room.area, id));
    id.0
}

fn reject_drop(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let Some(drop) = find_drop(&world.drops, selector) else {
        return false;
    };
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    let _ = handle.reject_drop(drop.id);
    true
}

fn quest_drop_names(state: &LiteState, args: &[Value]) -> Value {
    let ids = int_list_arg(args.first());
    let include_rewards = bool_arg(args, 1);
    let include_requirements = bool_arg(args, 2);
    let Some(world) = state.world() else {
        return Value::List(Vec::new());
    };
    let mut names = Vec::new();
    for id in ids {
        let Some(q) = world.quests.get(&QuestId(id)) else {
            continue;
        };
        if include_rewards {
            for reward in &q.rewards {
                if reward.id.0 > 0 {
                    names.push(Value::String(reward.name.clone()));
                }
            }
        }
        if include_requirements {
            for need in &q.turn_in {
                if need.id.0 > 0 {
                    names.push(Value::String(need.name.clone()));
                }
            }
        }
    }
    Value::List(names)
}

fn quest_eligibility(state: &LiteState, ids_arg: Option<&Value>) -> Value {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return Value::List(Vec::new());
    };
    let mut actions = Vec::new();
    for id in int_list_arg(ids_arg) {
        let qid = QuestId(id);
        let Some(q) = world.quests.get(&qid) else {
            actions.push(bridge::from_json(json!({ "id": id, "action": "load" })));
            continue;
        };
        if world.accepted_quests.contains(&qid) {
            if quest_max_turn_ins(q, &world) > 0 {
                let needs_choice = q
                    .rewards
                    .iter()
                    .any(|r| r.reward_kind == RewardKind::Chosen && r.id.0 > 0);
                actions.push(bridge::from_json(json!({
                    "id": id,
                    "action": "complete",
                    "needsChoice": needs_choice,
                })));
            }
        } else if world.quest_status(q) == Some(QuestStatus::Available) {
            actions.push(bridge::from_json(json!({ "id": id, "action": "accept" })));
        }
    }
    Value::List(actions)
}

fn fake_complete_quest(state: &LiteState, id: QuestId) -> bool {
    let Some(world) = state.world() else {
        return false;
    };
    let (Some(q), Some(me)) = (world.quests.get(&id), &world.me) else {
        return false;
    };
    if q.slot < 0 || q.value < 1 || q.value > MAX_SLOT_VALUE {
        return false;
    }
    let reached = me.quests.slot_value(q.slot);
    if reached < q.value
        && let Some(handle) = state.auth.handle()
    {
        let packet = json!({
            "t": "xt",
            "b": { "r": -1, "o": { "cmd": "updateQuest", "iIndex": q.slot, "iValue": q.value } }
        })
        .to_string();
        handle.inject(&packet);
    }
    true
}

fn accept_quest(state: &LiteState, id: QuestId) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let Some(room) = &world.room else {
        return false;
    };
    let Some(q) = world.quests.get(&id) else {
        return false;
    };
    if world.accepted_quests.contains(&id)
        || world.quest_status(q) != Some(QuestStatus::Available)
        || !action_available(state, "acceptQuest", Instant::now())
    {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.send_limited("acceptQuest", &packet::accept_quest(room.area, id));
    true
}

fn submit_quest(
    state: &LiteState,
    id: QuestId,
    reward_item_id: i64,
    requested: Option<i64>,
) -> &'static str {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return "ineligible";
    };
    let Some(room) = &world.room else {
        return "ineligible";
    };
    let Some(q) = world.quests.get(&id) else {
        return "ineligible";
    };
    if !world.accepted_quests.contains(&id) {
        return "ineligible";
    }
    let maximum = i64::from(quest_max_turn_ins(q, &world));
    let turn_ins = requested.unwrap_or(maximum);
    if turn_ins < 1 || turn_ins > maximum {
        return "ineligible";
    }
    let has_choices = q
        .rewards
        .iter()
        .any(|r| r.reward_kind == RewardKind::Chosen && r.id.0 > 0);
    let choice = if has_choices {
        if q.rewards
            .iter()
            .any(|r| r.reward_kind == RewardKind::Chosen && r.id.0 == reward_item_id)
        {
            Some(ItemId(reward_item_id))
        } else {
            return "blocked";
        }
    } else {
        None
    };
    if !action_available(state, "tryQuestComplete", Instant::now()) {
        return "blocked";
    }
    let Some(handle) = state.auth.handle() else {
        return "blocked";
    };
    handle.send_limited(
        "tryQuestComplete",
        &packet::try_quest_complete(room.area, id, choice, turn_ins),
    );
    "sent"
}

fn can_buy_shop_item(state: &LiteState, selector: &Value, qty: i64) -> bool {
    let Some(qty) = u32::try_from(qty).ok().filter(|q| *q > 0) else {
        return false;
    };
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let Some(shop) = world.shop.as_deref() else {
        return false;
    };
    let Some(item) = find_shop_item(shop, selector) else {
        return false;
    };
    world.purchase_refusal(shop, item, qty).is_none()
}

fn buy_shop_item(state: &LiteState, selector: &Value, qty: i64) -> bool {
    if !can_buy_shop_item(state, selector, qty) {
        return false;
    }
    let Ok(qty) = u32::try_from(qty) else {
        return false;
    };
    let Some(listing) = state
        .world()
        .and_then(|w| find_shop_item(w.shop.as_deref()?, selector).map(|i| i.listing))
    else {
        return false;
    };
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.buy_now(listing, qty)
}

fn can_enhance_item(state: &LiteState, selector: &Value) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(me), Some(shop)) = (&world.me, world.shop.as_deref()) else {
        return false;
    };
    let Some(enh) = find_shop_item(shop, selector) else {
        return false;
    };
    if !enh.info.kind.eq_ignore_ascii_case("enhancement") || enh.info.details.level > me.level {
        return false;
    }
    if shop.locked(me) || (enh.info.member && !me.member) || enh.quest_locked(me) {
        return false;
    }
    let balance = if enh.info.coins { me.coins } else { me.gold };
    balance >= enh.info.details.cost
}

fn enhance_shop_item(state: &LiteState, selector: &Value, item_id: ItemId) -> bool {
    if !can_enhance_item(state, selector) || !action_available(state, "buyItem", Instant::now()) {
        return false;
    }
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let (Some(room), Some(shop)) = (&world.room, world.shop.as_deref()) else {
        return false;
    };
    let Some(enh) = find_shop_item(shop, selector) else {
        return false;
    };
    if !world.inventory.iter().any(|i| i.id == item_id) {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.send_limited(
        "buyItem",
        &packet::enhance_item_shop(room.area, item_id, enh.id, shop.id),
    );
    true
}

fn sell_item(state: &LiteState, selector: &Value, qty: i64) -> bool {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return false;
    };
    let Some(room) = &world.room else {
        return false;
    };
    let Some(item) = world
        .inventory
        .iter()
        .filter(|i| i.pool() != Pool::House)
        .find(|i| matches_selector(i, selector))
    else {
        return false;
    };
    let amount = if qty == -1 {
        item.qty
    } else if let Ok(amount) = u32::try_from(qty) {
        amount
    } else {
        return false;
    };
    let decor = matches!(item.info.kind.as_str(), "Floor Item" | "Wall Item");
    if amount == 0
        || amount > item.qty
        || (item.equipped && (!decor || item.qty <= 1))
        || item.info.meta.contains("NoSell")
        || !action_available(state, "sellItem", Instant::now())
    {
        return false;
    }
    let Some(handle) = state.auth.handle() else {
        return false;
    };
    handle.send_limited(
        "sellItem",
        &packet::sell_item(room.area, item.id, amount, item.char_item_id),
    );
    true
}

fn provoke_cell(state: &LiteState) {
    let Some(world) = state.world().filter(|w| has_avatar(w)) else {
        return;
    };
    let (Some(me), Some(room)) = (&world.me, &world.room) else {
        return;
    };
    if me.state == CombatState::Dead {
        return;
    }
    let ids: Vec<MonMapId> = room
        .monsters
        .iter()
        .filter(|m| m.cell.eq_ignore_ascii_case(&room.cell) && m.alive())
        .map(|m| m.id)
        .collect();
    if !ids.is_empty()
        && let Some(handle) = state.auth.handle()
    {
        let _ = handle.send_now(&packet::aggro_mon(room.area, &ids));
    }
}

pub(super) fn quest_status_for_skua(q: &mira_lite::Quest, world: &World) -> Option<&'static str> {
    if !world.accepted_quests.contains(&q.id) {
        return None;
    }
    if quest::turn_in_limit(q, world.held()).is_ok_and(|times| times > 0) {
        Some("c")
    } else {
        Some("p")
    }
}

pub(super) fn item_to_wire_json(item: &mira_lite::Item) -> Json {
    let mut map = Map::new();
    map.insert("ItemID".into(), json!(item.id.0));
    map.insert("CharItemID".into(), json!(item.char_item_id.0));
    map.insert("sName".into(), json!(item.info.name));
    map.insert("sDesc".into(), json!(item.info.details.description));
    map.insert("iQty".into(), json!(item.qty));
    map.insert("iStk".into(), json!(item.info.max_stack));
    map.insert("sType".into(), json!(item.info.kind));
    map.insert("sES".into(), json!(item.info.slot));
    map.insert("sMeta".into(), json!(item.info.meta));
    map.insert("sLink".into(), json!(item.info.link));
    map.insert("sFile".into(), json!(item.info.file));
    map.insert("bCoins".into(), json!(u8::from(item.info.coins)));
    map.insert("bUpg".into(), json!(u8::from(item.info.member)));
    map.insert("bHouse".into(), json!(u8::from(item.info.house)));
    map.insert("bEquip".into(), json!(u8::from(item.equipped)));
    map.insert("bWear".into(), json!(u8::from(item.worn)));
    map.insert("iCost".into(), json!(item.info.details.cost));
    map.insert("iLvl".into(), json!(item.info.details.level));
    if let Some(enh) = &item.enhancement {
        map.insert("EnhID".into(), json!(enh.id));
        map.insert("EnhLvl".into(), json!(enh.level));
        map.insert("EnhPatternID".into(), json!(enh.pattern));
        map.insert("ProcID".into(), json!(enh.proc_id));
    }
    Json::Object(map)
}

pub(super) fn temp_to_wire_json(item: &mira_lite::TempItem) -> Json {
    json!({
        "ItemID": item.id.0,
        "sName": item.info.name,
        "iQty": item.qty,
        "iStk": item.info.max_stack,
        "sType": item.info.kind,
        "sES": item.info.slot,
        "bTemp": 1,
    })
}

pub(super) fn monster_to_wire_json(mon: &mira_lite::Monster) -> Json {
    json!({
        "MonID": mon.mon_id.0,
        "MonMapID": mon.id.0,
        "strMonName": mon.name,
        "sRace": mon.race,
        "strFrame": mon.cell,
        "iLvl": mon.level,
        "intHP": mon.hp,
        "intHPMax": mon.max_hp,
        "intState": combat_state_code(mon.state),
        "bRed": u8::from(mon.aggressive),
    })
}

pub(super) fn quest_to_wire_json(q: &mira_lite::Quest, world: &World) -> Json {
    let status = quest_status_for_skua(q, world);
    let turnin: Vec<Json> = q
        .turn_in
        .iter()
        .map(|need| {
            json!({
                "ItemID": need.id.0,
                "sName": need.name,
                "iQty": need.qty,
                "iStk": need.max_stack,
                "bTemp": u8::from(need.temp),
            })
        })
        .collect();
    let reward: Vec<Json> = q
        .rewards
        .iter()
        .map(|r| {
            json!({
                "ItemID": r.id.0,
                "sName": r.name,
                "iQty": r.qty,
                "iStk": r.max_stack,
                "iRate": r.chance,
            })
        })
        .collect();
    json!({
        "QuestID": q.id.0,
        "sName": q.name,
        "sDesc": q.description,
        "sEndText": q.end_text,
        "status": status,
        "bOnce": u8::from(q.once),
        "iSlot": q.slot,
        "iValue": q.value,
        "sField": q.period.as_ref().map(|p| p.field.as_str()),
        "iIndex": q.period.as_ref().map_or(-1, |p| p.index),
        "bUpg": u8::from(q.member),
        "iLvl": q.level,
        "iGold": q.gold,
        "iExp": q.exp,
        "turnin": turnin,
        "reward": reward,
    })
}

pub(super) fn shop_to_wire_json(shop: &mira_lite::Shop) -> Json {
    let items: Vec<Json> = shop
        .items
        .iter()
        .map(|item| {
            json!({
                "ShopItemID": item.listing.0,
                "ItemID": item.id.0,
                "sName": item.info.name,
                "sDesc": item.info.details.description,
                "iCost": item.info.details.cost,
                "iQty": item.qty,
                "iStk": item.info.max_stack,
                "sType": item.info.kind,
                "sES": item.info.slot,
                "bCoins": u8::from(item.info.coins),
                "bUpg": u8::from(item.info.member),
                "bHouse": u8::from(item.info.house),
                "iLvl": item.info.details.level,
                "FactionID": item.faction.map_or(0, |f| f.0),
                "sFaction": item.faction_name,
                "iReqRep": item.required_rep,
            })
        })
        .collect();
    json!({
        "ShopID": shop.id.0,
        "sName": shop.name,
        "bHouse": u8::from(shop.house),
        "bLimited": u8::from(shop.limited),
        "items": items,
    })
}

pub(super) fn pool_of_item_json(item: &Json) -> Pool {
    if item
        .get("bHouse")
        .and_then(|v| v.as_i64().or_else(|| v.as_bool().map(i64::from)))
        .is_some_and(|n| n != 0)
    {
        return Pool::House;
    }
    let slot = item.get("sES").and_then(Json::as_str).unwrap_or("");
    let kind = item.get("sType").and_then(Json::as_str).unwrap_or("");
    let id = item.get("ItemID").and_then(Json::as_i64).unwrap_or(0);
    if slot == "ar" || kind.eq_ignore_ascii_case("Class") {
        Pool::Class
    } else if id == 45739 || (slot == "None" && !kind.eq_ignore_ascii_case("Item")) {
        Pool::Misc
    } else {
        Pool::Bag
    }
}

pub(super) fn auras_to_skua_json(auras: &mira_lite::Auras, now: Instant) -> Json {
    let list: Vec<Json> = auras
        .live(now)
        .map(|aura| {
            let val = match &aura.value {
                Some(mira_lite::AuraValue::Number(n)) if n.is_finite() => json!(n),
                Some(mira_lite::AuraValue::Text(s)) => json!(s),
                _ => json!(1),
            };
            json!({
                "nam": aura.name,
                "val": val,
                "cat": aura.category,
                "dur": aura.duration,
                "icon": aura.icon,
                "persist": aura.persistent,
            })
        })
        .collect();
    Json::Array(list)
}

pub(super) fn pool_str_from_json(item: &Json) -> &'static str {
    rows::pool_name(pool_of_item_json(item))
}
