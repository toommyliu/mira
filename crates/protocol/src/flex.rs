//! SmartFox encodes a field as either a number or text, and omits it with null.
use serde::{
    Deserializer,
    de::{self, IgnoredAny},
};
use std::{borrow::Cow, fmt};

enum Scalar<'a> {
    Number(f64),
    Text(Cow<'a, str>),
    Flag(bool),
    Missing,
}

struct Read;
impl<'de> de::Visitor<'de> for Read {
    type Value = Scalar<'de>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a scalar")
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Scalar::Missing)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Scalar::Flag(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Scalar::Number(v as f64))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Scalar::Number(v as f64))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(Scalar::Number(v))
    }
    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(Scalar::Text(Cow::Borrowed(v)))
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Scalar::Text(Cow::Owned(v.to_owned())))
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Scalar::Missing)
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Scalar::Missing)
    }
}

pub fn number<'de, D: Deserializer<'de>>(input: D) -> Result<Option<f64>, D::Error> {
    Ok(match input.deserialize_any(Read)? {
        Scalar::Number(n) => Some(n),
        Scalar::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite()))
}

pub fn integer<'de, D: Deserializer<'de>, T: TryFrom<i64>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Ok(number(input)?.and_then(whole))
}

pub fn whole<T: TryFrom<i64>>(number: f64) -> Option<T> {
    if !(i64::MIN as f64..i64::MAX as f64).contains(&number) || number.fract() != 0.0 {
        return None;
    }
    T::try_from(number as i64).ok()
}

pub fn flag<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(match input.deserialize_any(Read)? {
        Scalar::Flag(value) => value,
        Scalar::Number(n) => n.is_finite() && n != 0.0,
        Scalar::Text(s) => matches!(s.trim(), "1" | "true"),
        Scalar::Missing => false,
    })
}

pub fn text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(match input.deserialize_any(Read)? {
        Scalar::Text(s) => s.into_owned(),
        _ => String::new(),
    })
}

pub fn present<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(Some(text(input)?).filter(|s| !s.is_empty()))
}

pub(crate) fn aura_value<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<crate::AuraValue>, D::Error> {
    Ok(match input.deserialize_any(Read)? {
        Scalar::Text(s) => Some(crate::AuraValue::Text(s.into_owned())),
        Scalar::Number(n) if n.is_finite() => Some(crate::AuraValue::Number(n)),
        _ => None,
    })
}
