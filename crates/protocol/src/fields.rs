//! Lenient conversions for optional fields in game events.
use serde::{Deserialize, Deserializer, de::IgnoredAny};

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

pub(crate) fn keyed<'de, D: Deserializer<'de>, K: Deserialize<'de>, T: Deserialize<'de>>(
    input: D,
    assign: fn(K, &mut T),
) -> Result<Vec<T>, D::Error> {
    struct Keyed<K, T>(fn(K, &mut T));

    impl<'de, K: Deserialize<'de>, T: Deserialize<'de>> serde::de::Visitor<'de> for Keyed<K, T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("an object or array")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while let Some((key, mut entry)) = map.next_entry()? {
                (self.0)(key, &mut entry);
                entries.push(entry);
            }
            Ok(entries)
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, rows: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(serde::de::value::SeqAccessDeserializer::new(rows))
        }
    }

    input.deserialize_any(Keyed(assign))
}

pub fn values<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Vec<T>, D::Error> {
    keyed::<_, IgnoredAny, T>(input, |_, _| {})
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
