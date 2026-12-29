use std::fmt;

use serde::de::{Error, Visitor};
use serde::{Deserialize, Deserializer};

pub fn int<'de, D: Deserializer<'de>, T: TryFrom<i64>>(d: D) -> Result<T, D::Error> {
    T::try_from(d.deserialize_any(Integer)?).map_err(|_| D::Error::custom("integer out of range"))
}

pub fn float<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    d.deserialize_any(Number)
}

pub fn bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    d.deserialize_any(Flag)
}

pub fn opt_int<'de, D: Deserializer<'de>, T: TryFrom<i64>>(d: D) -> Result<Option<T>, D::Error> {
    #[derive(Deserialize)]
    #[serde(bound(deserialize = "T: TryFrom<i64>"))]
    struct Int<T>(#[serde(deserialize_with = "int")] T);
    Ok(Option::<Int<T>>::deserialize(d)?.map(|n| n.0))
}

pub fn opt_float<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    #[derive(Deserialize)]
    struct Float(#[serde(deserialize_with = "float")] f64);
    Ok(Option::<Float>::deserialize(d)?.map(|n| n.0))
}

pub fn opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    #[derive(Deserialize)]
    struct Bool(#[serde(deserialize_with = "bool")] bool);
    Ok(Option::<Bool>::deserialize(d)?.map(|b| b.0))
}

struct Integer;

impl Visitor<'_> for Integer {
    type Value = i64;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an integer or integer string")
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<i64, E> {
        Ok(value)
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<i64, E> {
        i64::try_from(value).map_err(E::custom)
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<i64, E> {
        integral(value).ok_or_else(|| E::custom("invalid integer"))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<i64, E> {
        let value = value.trim();
        if value.contains(['.', 'e', 'E']) {
            self.visit_f64(value.parse().map_err(E::custom)?)
        } else {
            value.parse().map_err(E::custom)
        }
    }
}

pub(crate) fn integral(value: f64) -> Option<i64> {
    // JSON integers outside i64 can round to either endpoint when delivered as f64.
    (value.fract() == 0.0 && value > i64::MIN as f64 && value < i64::MAX as f64)
        .then_some(value as i64)
}

struct Number;

impl Visitor<'_> for Number {
    type Value = f64;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a finite number or numeric string")
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<f64, E> {
        Ok(value as f64)
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<f64, E> {
        Ok(value as f64)
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<f64, E> {
        value
            .is_finite()
            .then_some(value)
            .ok_or_else(|| E::custom("non-finite number"))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<f64, E> {
        self.visit_f64(value.trim().parse().map_err(E::custom)?)
    }
}

struct Flag;

impl Visitor<'_> for Flag {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("true, false, 1 or 0")
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<bool, E> {
        Ok(value)
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<bool, E> {
        match value {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(E::custom("invalid flag")),
        }
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<bool, E> {
        self.visit_u64(value as u64)
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<bool, E> {
        match value {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(E::custom("invalid flag")),
        }
    }
}
