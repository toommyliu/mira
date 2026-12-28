use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mira_lite::{
    AuraValue, Auras, CombatState, DropOffer, Faction, Item, Me, Monster, Player, Pool, Quest,
    QuestStatus, RewardKind, Room, Shop, ShopItem, TempItem, World, quest, rank,
};
use serde_json::{Map, Value as Json, json};

use crate::bridge::{self, Value};

pub(super) fn unix_now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}

pub(super) fn same_name(stored: &str, wanted: &str) -> bool {
    let stored = stored.trim();
    let wanted = wanted.trim();
    stored.eq_ignore_ascii_case(wanted)
}

pub(super) fn combat_state_code(state: CombatState) -> i32 {
    match state {
        CombatState::Dead => 0,
        CombatState::Idle => 1,
        CombatState::InCombat => 2,
    }
}

pub(super) fn pool_name(pool: Pool) -> &'static str {
    match pool {
        Pool::Bag => "bag",
        Pool::Misc => "misc",
        Pool::House => "house",
        Pool::Class => "class",
    }
}

pub(super) fn selector_name(selector: &Value) -> Option<&str> {
    let Value::Object(fields) = selector else {
        return None;
    };
    match fields.get("name") {
        Some(Value::String(name)) => Some(name.as_str()),
        _ => None,
    }
}

pub(super) fn selector_int(selector: &Value, key: &str) -> Option<i64> {
    let Value::Object(fields) = selector else {
        return None;
    };
    match fields.get(key) {
        Some(Value::Number(n)) if n.is_finite() && n.fract() == 0.0 => Some(*n as i64),
        _ => None,
    }
}

pub(super) fn find_item<'a>(items: &'a [Item], selector: &Value) -> Option<&'a Item> {
    if let Some(name) = selector_name(selector) {
        return items.iter().find(|item| same_name(&item.info.name, name));
    }
    let id = selector_int(selector, "itemId")?;
    items.iter().find(|item| item.id.0 == id)
}

pub(super) fn find_temp_item<'a>(items: &'a [TempItem], selector: &Value) -> Option<&'a TempItem> {
    if let Some(name) = selector_name(selector) {
        return items.iter().find(|item| same_name(&item.info.name, name));
    }
    let id = selector_int(selector, "itemId")?;
    items.iter().find(|item| item.id.0 == id)
}

pub(super) fn find_drop<'a>(drops: &'a [DropOffer], selector: &Value) -> Option<&'a DropOffer> {
    if matches!(selector, Value::Null | Value::Undefined) {
        return drops.first();
    }
    if let Some(name) = selector_name(selector) {
        return drops.iter().find(|drop| same_name(&drop.info.name, name));
    }
    let id = selector_int(selector, "itemId")?;
    drops.iter().find(|drop| drop.id.0 == id)
}

pub(super) fn find_shop_item<'a>(shop: &'a Shop, selector: &Value) -> Option<&'a ShopItem> {
    if let Some(shop_item_id) = selector_int(selector, "shopItemId") {
        return shop
            .items
            .iter()
            .find(|item| item.listing.0 == shop_item_id);
    }
    if let Some(name) = selector_name(selector) {
        return shop
            .items
            .iter()
            .find(|item| same_name(&item.info.name, name));
    }
    let id = selector_int(selector, "itemId")?;
    shop.items.iter().find(|item| item.id.0 == id)
}

pub(super) fn gear_boosts(meta: &str) -> Json {
    let mut boosts = Vec::new();
    for entry in meta.split(',') {
        let Some((key, value)) = entry.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let Ok(multiplier) = value.trim().parse::<f64>() else {
            continue;
        };
        if !multiplier.is_finite() || multiplier <= 1.0 {
            continue;
        }
        let percent = ((multiplier - 1.0) * 100.0).round() as i64;
        let boost = match key.as_str() {
            "dmgall" => json!({"kind": "damage", "against": "all", "percent": percent}),
            "undead" | "human" | "chaos" | "dragonkin" | "orc" | "drakath" | "elemental" => {
                json!({"kind": "damage", "against": key, "percent": percent})
            }
            "cp" => json!({"kind": "classPoints", "percent": percent}),
            "gold" => json!({"kind": "gold", "percent": percent}),
            "rep" => json!({"kind": "rep", "percent": percent}),
            "exp" => json!({"kind": "xp", "percent": percent}),
            _ => continue,
        };
        boosts.push(boost);
    }
    Json::Array(boosts)
}

pub(super) fn item_row(item: &Item) -> Value {
    let is_class = item.info.kind == "Class";
    let quantity = if is_class { 1 } else { item.qty };
    let enh = item.enhancement.as_ref();
    let mut row = json!({
        "itemId": item.id.0,
        "charItemId": item.char_item_id.0,
        "name": item.info.name,
        "description": item.info.details.description,
        "quantity": quantity,
        "maxStack": item.info.max_stack,
        "category": item.info.kind,
        "slot": item.info.slot,
        "link": item.info.link,
        "meta": item.info.meta,
        "boosts": gear_boosts(&item.info.meta),
        "file": item.info.file,
        "equipped": item.equipped,
        "wearable": true,
        "worn": item.worn,
        "member": item.info.member,
        "coins": item.info.coins,
        "pool": pool_name(item.pool()),
        "classRank": if is_class { json!(rank::rank(item.qty)) } else { Json::Null },
        "enhId": enh.map_or(0, |e| e.id),
        "enhLevel": enh.map_or(0, |e| e.level),
        "enhPatternId": enh.map_or(0, |e| e.pattern),
        "enhProcId": enh.map_or(0, |e| e.proc_id),
        "enhDps": enh.and_then(|e| e.dps),
        "enhRange": enh.and_then(|e| e.range),
        "enhRarity": enh.and_then(|e| e.rarity),
    });
    if is_class {
        row["classPoints"] = json!(item.qty);
    }
    bridge::from_json(row)
}

pub(super) fn temp_item_row(item: &TempItem) -> Value {
    bridge::from_json(json!({
        "itemId": item.id.0,
        "name": item.info.name,
        "quantity": item.qty,
        "maxStack": item.info.max_stack,
    }))
}

pub(super) fn drop_row(drop: &DropOffer) -> Value {
    let enh = drop.enhancement();
    bridge::from_json(json!({
        "itemId": drop.id.0,
        "charItemId": 0,
        "name": drop.info.name,
        "description": drop.info.details.description,
        "quantity": drop.qty,
        "maxStack": drop.info.max_stack,
        "category": drop.info.kind,
        "slot": drop.info.slot,
        "link": drop.info.link,
        "meta": drop.info.meta,
        "boosts": gear_boosts(&drop.info.meta),
        "file": drop.info.file,
        "equipped": false,
        "wearable": false,
        "worn": false,
        "member": drop.info.member,
        "coins": drop.info.coins,
        "pool": pool_name(drop.info.pool()),
        "classRank": Json::Null,
        "enhId": enh.as_ref().map_or(0, |e| e.id),
        "enhLevel": enh.as_ref().map_or(0, |e| e.level),
        "enhPatternId": enh.as_ref().map_or(0, |e| e.pattern),
        "enhProcId": enh.as_ref().map_or(0, |e| e.proc_id),
    }))
}

pub(super) fn aura_value_json(value: &Option<AuraValue>) -> Json {
    match value {
        Some(AuraValue::Number(n)) if n.is_finite() => json!(n),
        Some(AuraValue::Text(s)) => json!(s),
        _ => Json::Null,
    }
}

pub(super) fn aura_rows_json(auras: &Auras, now: Instant, unix_ms: f64) -> Vec<Json> {
    auras
        .hud(now)
        .into_iter()
        .enumerate()
        .map(|(index, hud)| {
            let applied = auras
                .active
                .iter()
                .find(|aura| aura.name.eq_ignore_ascii_case(&hud.name));
            let expires_at = hud.expires.map(|at| {
                if at >= now {
                    unix_ms + (at - now).as_secs_f64() * 1000.0
                } else {
                    unix_ms - (now - at).as_secs_f64() * 1000.0
                }
            });
            json!({
                "seq": index + 1,
                "name": hud.name,
                "value": applied.map_or(Json::Null, |a| aura_value_json(&a.value)),
                "stack": hud.stacks,
                "category": applied.and_then(|a| a.category.clone()),
                "icon": hud.icon,
                "persistent": hud.persistent,
                "duration": hud.duration,
                "expiresAt": expires_at,
            })
        })
        .collect()
}

pub(super) fn aura_rows(auras: &Auras, now: Instant, unix_ms: f64) -> Value {
    bridge::from_json(Json::Array(aura_rows_json(auras, now, unix_ms)))
}

pub(super) fn monster_row(monster: &Monster, now: Instant, unix_ms: f64) -> Value {
    bridge::from_json(json!({
        "monMapId": monster.id.0,
        "monsterId": monster.mon_id.0,
        "name": monster.name,
        "race": monster.race,
        "cell": monster.cell,
        "hp": monster.hp,
        "maxHp": monster.max_hp,
        "level": monster.level,
        "state": combat_state_code(monster.state),
        "available": monster.alive(),
        "aggressive": monster.aggressive,
        "auras": aura_rows_json(&monster.auras, now, unix_ms),
    }))
}

pub(super) fn target_monster_row(monster: &Monster, now: Instant, unix_ms: f64) -> Value {
    bridge::from_json(json!({
        "type": "monster",
        "hp": monster.hp,
        "maxHp": monster.max_hp,
        "state": combat_state_code(monster.state),
        "cell": monster.cell,
        "monsterId": monster.mon_id.0,
        "monMapId": monster.id.0,
        "level": monster.level,
        "race": monster.race,
        "name": monster.name,
        "aggressive": monster.aggressive,
        "auras": aura_rows_json(&monster.auras, now, unix_ms),
    }))
}

pub(super) fn player_row(player: &Player, now: Instant, unix_ms: f64) -> Value {
    let reported = player.x != 0 || player.y != 0;
    bridge::from_json(json!({
        "hp": player.hp,
        "maxHp": player.max_hp,
        "state": combat_state_code(player.state),
        "cell": player.cell.as_deref().unwrap_or(""),
        "afk": player.away,
        "level": player.level,
        "mp": player.mp,
        "maxMp": player.max_mp,
        "pad": player.pad.as_deref().unwrap_or(""),
        "username": player.name,
        "name": player.name,
        "userId": player.eid.0,
        "x": if reported { json!(player.x) } else { Json::Null },
        "y": if reported { json!(player.y) } else { Json::Null },
        "auras": aura_rows_json(&player.auras, now, unix_ms),
    }))
}

pub(super) fn self_player_row(me: &Me, room: &Room, now: Instant, unix_ms: f64) -> Value {
    let reported = room.x != 0 || room.y != 0;
    bridge::from_json(json!({
        "hp": me.hp,
        "maxHp": me.max_hp,
        "state": combat_state_code(me.state),
        "cell": room.cell,
        "afk": me.away,
        "level": me.level,
        "mp": me.mp,
        "maxMp": me.max_mp,
        "pad": room.pad,
        "username": me.name,
        "name": me.name,
        "userId": me.id.0,
        "x": if reported { json!(room.x) } else { Json::Null },
        "y": if reported { json!(room.y) } else { Json::Null },
        "auras": aura_rows_json(&me.auras, now, unix_ms),
    }))
}

pub(super) fn faction_row(faction: &Faction) -> Value {
    bridge::from_json(json!({
        "FactionID": faction.id.0,
        "sName": faction.name,
        "iRank": faction.rank,
        "iRep": faction.rep,
    }))
}

pub(super) fn identity_fields(me: &Me, map: &mut Map<String, Json>) {
    map.insert("strUsername".into(), json!(me.name));
    map.insert(
        "guild".into(),
        me.guild
            .as_ref()
            .map_or(Json::Null, |name| json!({ "Name": name })),
    );
    map.insert("intLevel".into(), json!(me.level));
    map.insert("strClassName".into(), json!(me.class_name));
}

pub(super) fn quest_status_name(q: &Quest, world: &World) -> &'static str {
    if world.accepted_quests.contains(&q.id) {
        return "inProgress";
    }
    match world.quest_status(q) {
        Some(QuestStatus::Done) => "done",
        Some(QuestStatus::DoneThisPeriod) => "waitingForReset",
        Some(QuestStatus::Available) => "available",
        Some(QuestStatus::Locked) | None => "locked",
    }
}

pub(super) fn quest_cadence(q: &Quest) -> &'static str {
    match q.period.as_ref().map(|p| p.field.as_str()) {
        None => "none",
        Some("im0") => "monthly",
        Some("iw0") => "weekly",
        Some(_) => "daily",
    }
}

pub(super) fn quest_max_turn_ins(q: &Quest, world: &World) -> u32 {
    let Ok(held) = quest::turn_in_limit(q, world.held()) else {
        return 0;
    };
    if held == 0 {
        return 0;
    }
    if q.period.is_none() && !q.once && held > 1 {
        held
    } else {
        1
    }
}

pub(super) fn quest_row(q: &Quest, world: &World) -> Value {
    let requirements: Vec<Json> = q
        .turn_in
        .iter()
        .map(|need| {
            json!({
                "itemId": need.id.0,
                "name": need.name,
                "quantity": need.qty,
            })
        })
        .collect();
    let rewards: Vec<Json> = q
        .rewards
        .iter()
        .map(|reward| {
            let kind = match reward.reward_kind {
                RewardKind::Chosen => "choice",
                RewardKind::Rolled => "roll",
                RewardKind::Random => "random",
                RewardKind::Always | RewardKind::Other(_) => "guaranteed",
            };
            json!({
                "itemId": reward.id.0,
                "name": reward.name,
                "quantity": reward.qty,
                "maxStack": reward.max_stack,
                "kind": kind,
                "dropChance": reward.chance,
            })
        })
        .collect();
    let has_record = q.slot >= 0 && q.value >= 1;
    bridge::from_json(json!({
        "id": q.id.0,
        "name": q.name,
        "status": quest_status_name(q, world),
        "cadence": quest_cadence(q),
        "once": q.once,
        "slot": if has_record { json!(q.slot) } else { Json::Null },
        "value": if has_record { json!(q.value) } else { Json::Null },
        "requirements": requirements,
        "rewards": rewards,
    }))
}

pub(super) fn shop_item_row(item: &ShopItem) -> Value {
    let requirements: Vec<Json> = item
        .merge
        .iter()
        .map(|need| {
            json!({
                "itemId": need.id.0,
                "name": need.name,
                "quantity": need.qty,
            })
        })
        .collect();
    let faction = item.faction.filter(|f| f.0 > 1).map(|f| {
        json!({
            "id": f.0,
            "name": item.faction_name,
            "rep": item.required_rep,
        })
    });
    bridge::from_json(json!({
        "shopItemId": item.listing.0,
        "itemId": item.id.0,
        "name": item.info.name,
        "description": item.info.details.description,
        "category": item.info.kind,
        "slot": item.info.slot,
        "patternId": item.enhancement.pattern_id().unwrap_or(0),
        "procId": item.enhancement.proc_id().unwrap_or(0),
        "quantity": item.qty,
        "maxStack": item.info.max_stack,
        "cost": item.info.details.cost,
        "coins": item.info.coins,
        "member": item.info.member,
        "level": item.info.details.level,
        "faction": faction,
        "requirements": requirements,
    }))
}

pub(super) fn shop_row(shop: &Shop) -> Value {
    let merge = shop.items.iter().any(|item| !item.merge.is_empty());
    let items: Vec<Value> = shop.items.iter().map(shop_item_row).collect();
    let mut map = std::collections::BTreeMap::new();
    map.insert("id".into(), Value::Number(shop.id.0 as f64));
    map.insert("name".into(), Value::String(shop.name.clone()));
    map.insert("merge".into(), Value::Bool(merge));
    map.insert("limited".into(), Value::Bool(shop.limited));
    map.insert("house".into(), Value::Bool(shop.house));
    map.insert("items".into(), Value::List(items));
    Value::Object(map)
}
