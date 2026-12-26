use serde::{Deserialize, Serialize};

use super::inventory::{row, rows};
use crate::bridge::{self, BridgeError, Loader, Value, packets::wire};

#[derive(Deserialize)]
pub(crate) struct AuraChange {
    #[serde(default, deserialize_with = "wire::text")]
    pub(crate) cmd: String,
    #[serde(rename = "tInf", default, deserialize_with = "wire::text")]
    pub(crate) targets: String,
    #[serde(default)]
    pub(crate) auras: Vec<AuraEntry>,
    pub(crate) aura: Option<AuraEntry>,
}

#[derive(Deserialize)]
pub(crate) struct AuraEntry {
    #[serde(rename = "nam", default, deserialize_with = "wire::text")]
    pub(crate) name: String,
    #[serde(rename = "dur", default, deserialize_with = "wire::number")]
    pub(crate) duration: Option<f64>,
    #[serde(rename = "stk", default, deserialize_with = "wire::number")]
    pub(crate) stack: Option<f64>,
    #[serde(default, deserialize_with = "wire::present")]
    pub(crate) icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum AuraValue {
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Aura {
    name: String,
    value: Option<AuraValue>,
    stack: i32,
    pub(super) category: Option<String>,
    icon: Option<String>,
    pub(super) persistent: bool,
    pub(super) duration: f64,
    expires_at: Option<f64>,
}

impl Aura {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn stack(&self) -> i32 {
        self.stack
    }

    pub(crate) fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    pub(crate) fn number(&self) -> Option<f64> {
        match &self.value {
            Some(AuraValue::Number(number)) => Some(*number),
            Some(AuraValue::Text(text)) => text
                .trim()
                .parse()
                .ok()
                .filter(|number: &f64| number.is_finite()),
            None => None,
        }
    }

    pub(crate) fn is_named(&self, name: &str) -> bool {
        super::same_name(&self.name, name)
    }
}

fn aura_from(value: Value) -> Option<Aura> {
    let row = row(value)?;
    let name = row.text("name");
    if name.is_empty() {
        return None;
    }
    let present = |key: &str| Some(row.text(key)).filter(|text| !text.is_empty());
    Some(Aura {
        name,
        value: match row.0.get("value") {
            Some(Value::Number(number)) if number.is_finite() => Some(AuraValue::Number(*number)),
            Some(Value::String(text)) => Some(AuraValue::Text(text.clone())),
            _ => None,
        },
        stack: row.positive("stack").unwrap_or(1),
        category: present("category"),
        icon: present("icon"),
        persistent: row.flag("persistent"),
        duration: row
            .number("duration")
            .filter(|seconds| *seconds > 0.0)
            .unwrap_or(0.0),
        expires_at: row.number("expiresAt"),
    })
}

#[expect(clippy::disallowed_methods, reason = "lists all auras on the player")]
pub(crate) fn player(loader: &impl Loader) -> Result<Vec<Aura>, BridgeError> {
    Ok(from_rows(bridge::player::get_auras(loader)?))
}

pub(super) fn from_rows(value: Value) -> Vec<Aura> {
    rows(value, aura_from)
}

pub(crate) fn named(loader: &impl Loader, name: &str) -> Result<Option<Aura>, BridgeError> {
    Ok(aura_from(bridge::player::get_aura(loader, name)?))
}

pub(crate) fn has_any(auras: &[Aura], names: &[&str]) -> bool {
    auras
        .iter()
        .any(|aura| names.iter().any(|name| aura.is_named(name)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::testing::{FakeLoader, value};

    #[test]
    fn auras_report_their_value_stack_and_timer() {
        let loader = FakeLoader::new(|callback, _| {
            assert_eq!(callback, "player.getAuras");
            Ok(value(json!([
                { "name": "Spirit Power", "value": 40, "stack": 3, "category": "buff",
                  "persistent": false, "duration": 5, "expiresAt": 6_000 },
                { "name": "Skill Locked", "value": "Aura of Swords", "persistent": true,
                  "duration": 0 },
                { "icon": "isp1" }
            ])))
        });
        assert_eq!(
            serde_json::to_value(player(&loader).unwrap()).unwrap(),
            json!([
                {
                    "name": "Spirit Power",
                    "value": 40.0,
                    "stack": 3,
                    "category": "buff",
                    "icon": null,
                    "persistent": false,
                    "duration": 5.0,
                    "expiresAt": 6_000.0,
                },
                {
                    "name": "Skill Locked",
                    "value": "Aura of Swords",
                    "stack": 1,
                    "category": null,
                    "icon": null,
                    "persistent": true,
                    "duration": 0.0,
                    "expiresAt": null,
                },
            ])
        );
    }

    #[test]
    fn names_match_regardless_of_case() {
        let loader = FakeLoader::new(|_, _| Ok(value(json!([{ "name": "Positive Charge" }]))));
        let auras = player(&loader).unwrap();
        assert!(has_any(&auras, &["Negative Charge?", "positive charge"]));
        assert!(!has_any(&auras, &["Positive Charge?"]));
        assert!(has_any(&auras, &[" Positive Charge "]));
        assert!(auras[0].is_named("POSITIVE CHARGE"));
    }
}
