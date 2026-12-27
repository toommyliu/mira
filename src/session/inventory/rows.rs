use std::collections::BTreeMap;

use super::{Place, Stack, Stacks, Value, integer, object};

pub(super) fn number(value: i64) -> Value {
    Value::Number(value as f64)
}

pub(super) fn row(place: Place, item: &Stack) -> Value {
    let field = |key| item.number(key).map_or(Value::Null, number);
    let text = |key| Value::String(item.text(key).to_owned());
    let quantity = if place == Place::Drops {
        item.qty
    } else {
        item.quantity()
    };
    let mut fields = BTreeMap::from([
        ("itemId".into(), number(item.id.0)),
        ("name".into(), text("sName")),
        ("quantity".into(), number(quantity)),
        ("maxStack".into(), field("iStk")),
    ]);
    if place != Place::Temp {
        fields.extend(
            [
                (
                    "charItemId",
                    item.char_id.map_or(Value::Null, |id| number(id.0)),
                ),
                ("description", text("sDesc")),
                ("category", text("sType")),
                ("slot", text("sES")),
                ("link", text("sLink")),
                ("meta", text("sMeta")),
                ("boosts", Value::List(gear_boosts(item.text("sMeta")))),
                ("file", text("sFile")),
                ("equipped", Value::Bool(item.flag("bEquip"))),
                ("wearable", Value::Bool(item.wire().get("bWear").is_some())),
                ("worn", Value::Bool(item.flag("bWear"))),
                ("member", Value::Bool(item.flag("bUpg"))),
                ("coins", Value::Bool(item.flag("bCoins"))),
                ("pool", Value::String(item.pool.label().into())),
                ("classRank", item.class_rank().map_or(Value::Null, number)),
                ("enhId", field("EnhID")),
                ("enhLevel", field("EnhLvl")),
                ("enhPatternId", field("EnhPatternID")),
                ("enhProcId", field("ProcID")),
                ("enhDps", field("EnhDPS")),
                ("enhRange", field("EnhRng")),
                ("enhRarity", field("EnhRty")),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value)),
        );
        if item.class_rank().is_some() {
            fields.insert("classPoints".into(), number(item.qty));
        }
    }
    Value::Object(fields)
}

pub(super) fn boost_candidate(item: &Stack) -> Option<Value> {
    let category = item.text("sType");
    category.eq_ignore_ascii_case("ServerUse").then(|| {
        object([
            ("itemId", number(item.id.0)),
            ("name", Value::String(item.name().to_owned())),
            ("quantity", number(item.qty)),
            ("category", Value::String(category.to_owned())),
            ("link", Value::String(item.text("sLink").to_owned())),
        ])
    })
}

fn gear_boosts(meta: &str) -> Vec<Value> {
    let mut boosts = Vec::new();
    for entry in meta.split(',') {
        let mut parts = entry.split(':');
        let Some(key) = parts.next() else { continue };
        let Some(multiplier) = parts.next().and_then(|n| n.trim().parse::<f64>().ok()) else {
            continue;
        };
        if !multiplier.is_finite() || multiplier <= 1.0 {
            continue;
        }
        let percent = Value::Number(((multiplier - 1.0) * 100.0).round());
        let key = key.trim().to_ascii_lowercase();
        let kind = match key.as_str() {
            "cp" => "classPoints",
            "exp" => "xp",
            "gold" | "rep" => &key,
            "dmgall" | "undead" | "human" | "chaos" | "dragonkin" | "orc" | "drakath"
            | "elemental" => {
                let against = if key == "dmgall" { "all" } else { &key };
                boosts.push(object([
                    ("kind", Value::String("damage".into())),
                    ("against", Value::String(against.into())),
                    ("percent", percent),
                ]));
                continue;
            }
            _ => continue,
        };
        boosts.push(object([
            ("kind", Value::String(kind.into())),
            ("percent", percent),
        ]));
    }
    boosts
}

pub(super) fn best_enhanced(items: &Stacks, wanted: &BTreeMap<String, Value>) -> Value {
    let mut best = None;
    for item in items.iter() {
        let Some(Value::Object(kind)) = wanted.get(item.slot().0) else {
            continue;
        };
        if item.number("EnhID").unwrap_or_default() <= 0
            || kind.get("patternId").and_then(integer)
                != Some(item.number("EnhPatternID").unwrap_or_default())
            || kind.get("procId").and_then(integer)
                != Some(item.number("ProcID").unwrap_or_default().max(0))
        {
            continue;
        }
        let level = item.number("EnhLvl").unwrap_or_default();
        if best.is_none_or(|(_, prior)| level > prior) {
            best = Some((item.id, level));
        }
    }
    number(best.map_or(0, |(id, _)| id.0))
}
