use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) use mira_protocol::model::world::same_name;
use mira_protocol::state::world::{Auras, HudAura, MonsterSpawn};

use crate::bridge::{Value, from_json};

pub(crate) fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

pub(crate) fn number(value: Option<i32>) -> Value {
    value.map_or(Value::Null, |n| Value::Number(f64::from(n)))
}

pub(crate) fn text(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

pub(crate) fn integer(value: &Value) -> Option<i32> {
    match value {
        Value::Number(n) if f64::from(*n as i32) == *n => Some(*n as i32),
        _ => None,
    }
}

pub(crate) fn matches(monster: &MonsterSpawn, query: &Value) -> bool {
    match query {
        Value::Number(id) => monster.id.0 as f64 == *id,
        Value::String(name) => name == "*" || same_name(&monster.definition.name, name),
        Value::Object(selector) => selector
            .get("name")
            .or_else(|| selector.get("monsterMapId"))
            .is_some_and(|query| matches(monster, query)),
        _ => false,
    }
}

pub(crate) fn aura_rows(auras: &Auras, now: Instant) -> Value {
    if auras.hud.is_empty() {
        return Value::List(Vec::new());
    }
    let wall = unix_now();
    Value::List(
        auras
            .visible(now)
            .map(|hud| aura_row(auras, hud, now, wall))
            .collect(),
    )
}

pub(crate) fn unix_now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

pub(crate) fn aura_row(auras: &Auras, hud: &HudAura, now: Instant, wall: Duration) -> Value {
    let applied = auras.applied.iter().find(|a| a.name == hud.name);
    let expires = hud.expires.map_or(Value::Null, |end| {
        let time = wall
            .saturating_add(end.saturating_duration_since(now))
            .saturating_sub(now.saturating_duration_since(end));
        Value::Number(time.as_millis() as f64)
    });
    object([
        ("seq", Value::Number(hud.seq as f64)),
        ("name", Value::String(hud.name.clone())),
        (
            "value",
            applied.map_or(Value::Null, |a| from_json(a.value.clone())),
        ),
        ("stack", Value::Number(f64::from(hud.stacks))),
        (
            "category",
            applied
                .filter(|a| !a.category.is_empty())
                .map_or(Value::Null, |a| Value::String(a.category.clone())),
        ),
        ("icon", Value::String(hud.icon.clone())),
        ("persistent", Value::Bool(hud.persistent)),
        ("duration", Value::Number(hud.duration)),
        ("expiresAt", expires),
    ])
}
