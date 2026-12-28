use std::fmt;
use std::marker::PhantomData;

use serde::Deserializer;
use serde::de::{self, Visitor};
use serde_json::Value;

const I64_MAX_EXCLUSIVE_F64: f64 = 9_223_372_036_854_775_808.0;

struct IntVisitor<T>(PhantomData<T>);

impl<T: TryFrom<i64>> IntVisitor<T> {
    fn convert<E: de::Error>(n: i64) -> Result<T, E> {
        T::try_from(n).map_err(|_| E::custom(format!("{n} is out of range")))
    }
}

impl<T: TryFrom<i64>> Visitor<'_> for IntVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an integer or numeric string")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<T, E> {
        Self::convert(v)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<T, E> {
        let n = i64::try_from(v).map_err(|_| E::custom(format!("{v} is out of range")))?;
        Self::convert(n)
    }

    fn visit_f64<E: de::Error>(self, f: f64) -> Result<T, E> {
        if f.is_finite() && f.fract() == 0.0 && f >= i64::MIN as f64 && f < I64_MAX_EXCLUSIVE_F64 {
            Self::convert(f as i64)
        } else {
            Err(E::custom(format!("expected an integer, got {f}")))
        }
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<T, E> {
        let n = s
            .parse::<i64>()
            .map_err(|_| E::custom(format!("expected an integer, got {s:?}")))?;
        Self::convert(n)
    }
}

struct OptVisitor<V>(V);

impl<'de, V: Visitor<'de>> Visitor<'de> for OptVisitor<V> {
    type Value = Option<V::Value>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.expecting(f)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self.0).map(Some)
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        self.0.visit_bool(v).map(Some)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        self.0.visit_i64(v).map(Some)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        self.0.visit_u64(v).map(Some)
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        self.0.visit_f64(v).map(Some)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        self.0.visit_str(v).map(Some)
    }
}

struct FloatVisitor;

impl Visitor<'_> for FloatVisitor {
    type Value = f64;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a finite number or numeric string")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<f64, E> {
        Ok(v as f64)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<f64, E> {
        Ok(v as f64)
    }

    fn visit_f64<E: de::Error>(self, f: f64) -> Result<f64, E> {
        if f.is_finite() {
            Ok(f)
        } else {
            Err(E::custom(format!("expected a finite number, got {f}")))
        }
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<f64, E> {
        let f = s
            .parse::<f64>()
            .map_err(|_| E::custom(format!("expected a number, got {s:?}")))?;
        self.visit_f64(f)
    }
}

struct BoolVisitor;

impl Visitor<'_> for BoolVisitor {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a boolean flag")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<bool, E> {
        Ok(v)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<bool, E> {
        match v {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(E::custom("expected a flag")),
        }
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<bool, E> {
        match v {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(E::custom("expected a flag")),
        }
    }

    fn visit_str<E: de::Error>(self, s: &str) -> Result<bool, E> {
        match s {
            "0" | "false" => Ok(false),
            "1" | "true" => Ok(true),
            _ => Err(E::custom("expected a flag")),
        }
    }
}

pub fn int<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<i64>,
{
    d.deserialize_any(IntVisitor(PhantomData))
}

pub fn opt_int<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<i64>,
{
    d.deserialize_any(OptVisitor(IntVisitor(PhantomData)))
}

pub fn float<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    d.deserialize_any(FloatVisitor)
}

pub fn opt_float<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    d.deserialize_any(OptVisitor(FloatVisitor))
}

pub fn bool<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    d.deserialize_any(BoolVisitor)
}

pub fn opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    d.deserialize_any(OptVisitor(BoolVisitor))
}

pub fn keyed_rows(value: &Value) -> Vec<(Option<i64>, &Value)> {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, row)| (key.parse::<i64>().ok(), row))
            .collect(),
        Value::Array(items) => items.iter().map(|row| (None, row)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::keyed_rows;

    #[derive(Deserialize, Debug, PartialEq)]
    struct Fields {
        #[serde(deserialize_with = "super::int")]
        port: u16,
        #[serde(deserialize_with = "super::bool")]
        online: bool,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    struct OptionalFields {
        #[serde(default, deserialize_with = "super::opt_int")]
        id: Option<i64>,
        #[serde(default, deserialize_with = "super::opt_float")]
        rate: Option<f64>,
        #[serde(default, deserialize_with = "super::opt_bool")]
        flag: Option<bool>,
    }

    fn parse(value: serde_json::Value) -> Result<Fields, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn numbers_and_flags_parse_from_either_encoding() {
        let expected = Fields {
            port: 5588,
            online: true,
        };
        assert_eq!(parse(json!({"port": 5588, "online": 1})).unwrap(), expected);
        assert_eq!(
            parse(json!({"port": "5588", "online": true})).unwrap(),
            expected
        );
        assert_eq!(
            parse(json!({"port": 5588, "online": "1"})).unwrap(),
            expected
        );
        assert!(!parse(json!({"port": 1, "online": "false"})).unwrap().online);
        assert_eq!(
            parse(serde_json::from_str(r#"{"port": 5.588E3, "online": 1}"#).unwrap()).unwrap(),
            expected
        );
    }

    #[test]
    fn optional_deserializers_accept_null_and_values() {
        let nulls: OptionalFields =
            serde_json::from_value(json!({"id": null, "rate": null, "flag": null})).unwrap();
        assert_eq!(
            nulls,
            OptionalFields {
                id: None,
                rate: None,
                flag: None,
            }
        );
        let filled: OptionalFields =
            serde_json::from_value(json!({"id": "42", "rate": "7.5", "flag": "1"})).unwrap();
        assert_eq!(
            filled,
            OptionalFields {
                id: Some(42),
                rate: Some(7.5),
                flag: Some(true),
            }
        );
    }

    #[test]
    fn floats_reject_non_finite_strings() {
        #[derive(Deserialize)]
        struct Rate {
            #[serde(deserialize_with = "super::float")]
            rate: f64,
        }
        let rate = |value| serde_json::from_value::<Rate>(value).map(|r| r.rate).ok();
        assert_eq!(rate(json!({"rate": 50})), Some(50.0));
        assert_eq!(rate(json!({"rate": 12.5})), Some(12.5));
        assert_eq!(rate(json!({"rate": "7.5"})), Some(7.5));
        assert_eq!(rate(json!({"rate": "NaN"})), None);
        assert_eq!(rate(json!({"rate": "inf"})), None);
        assert_eq!(rate(json!({"rate": "abc"})), None);
    }

    #[test]
    fn values_outside_the_target_type_are_errors() {
        assert!(parse(json!({"port": 70000, "online": 1})).is_err());
        assert!(parse(json!({"port": "abc", "online": 1})).is_err());
        assert!(parse(json!({"port": 5588.5, "online": 1})).is_err());
        assert!(parse(json!({"port": 1, "online": 2})).is_err());
        assert!(parse(json!({"port": 9223372036854775808.0, "online": 1})).is_err());
    }

    #[test]
    fn keyed_rows_handles_both_maps_and_arrays() {
        let map = json!({"50": {"iQty": 2}, "bad": {"iQty": 1}});
        let rows = keyed_rows(&map);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|(k, v)| *k == Some(50) && v["iQty"] == 2));
        assert!(rows.iter().any(|(k, v)| k.is_none() && v["iQty"] == 1));

        let arr = json!([{"ItemID": 7, "iQty": 3}]);
        assert_eq!(keyed_rows(&arr), vec![(None, &arr[0])]);
        assert!(keyed_rows(&json!(null)).is_empty());
    }
}
