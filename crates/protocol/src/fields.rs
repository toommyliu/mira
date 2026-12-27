//! Lenient conversions for optional fields in game events.
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use std::marker::PhantomData;

pub fn number<'de, D: Deserializer<'de>>(input: D) -> Result<Option<f64>, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::Number(number) => number.as_f64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|number: &f64| number.is_finite()))
}

pub fn integer<'de, D: Deserializer<'de>, T: TryFrom<i64>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Ok(number(input)?.and_then(whole))
}

pub use crate::whole;

pub fn flag<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::Bool(flag) => flag,
        serde_json::Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        serde_json::Value::String(text) => matches!(text.trim(), "1" | "true"),
        _ => false,
    })
}

pub fn keyed<'de, D: Deserializer<'de>, K: Deserialize<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Vec<(K, T)>, D::Error> {
    struct Keyed<K, T>(PhantomData<(K, T)>);

    impl<'de, K: Deserialize<'de>, T: Deserialize<'de>> serde::de::Visitor<'de> for Keyed<K, T> {
        type Value = Vec<(K, T)>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Vec<(K, T)>, A::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = map.next_entry()? {
                entries.push(entry);
            }
            Ok(entries)
        }
    }

    input.deserialize_map(Keyed(PhantomData))
}

pub fn values<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Vec<T>, D::Error> {
    Ok(keyed::<_, IgnoredAny, T>(input)?
        .into_iter()
        .map(|(_, value)| value)
        .collect())
}

pub fn text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(text) => text,
        _ => String::new(),
    })
}

pub fn present<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(Some(text(input)?).filter(|text| !text.is_empty()))
}
