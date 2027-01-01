use mira_protocol::{ItemId, flex};
use serde::Deserialize;

#[derive(Deserialize, Debug, PartialEq)]
struct Fields {
    #[serde(default, deserialize_with = "flex::opt_int")]
    qty: Option<u16>,
    #[serde(default, deserialize_with = "flex::opt_float")]
    rate: Option<f64>,
    #[serde(default, deserialize_with = "flex::opt_bool")]
    flag: Option<bool>,
}

#[test]
fn absent_and_null_are_distinct_from_zero_and_false() {
    let empty = Fields {
        qty: None,
        rate: None,
        flag: None,
    };
    for input in ["{}", r#"{"qty":null,"rate":null,"flag":null}"#] {
        assert_eq!(serde_json::from_str::<Fields>(input).unwrap(), empty);
    }
    for (flag, value) in [
        ("true", true),
        ("false", false),
        ("0", false),
        ("1", true),
        (r#""true""#, true),
        (r#""false""#, false),
        (r#""1""#, true),
        (r#""0""#, false),
    ] {
        let input = format!(r#"{{"qty":"0","rate":"-0.25","flag":{flag}}}"#);
        assert_eq!(
            serde_json::from_str::<Fields>(&input).unwrap(),
            Fields {
                qty: Some(0),
                rate: Some(-0.25),
                flag: Some(value)
            }
        );
    }
}

#[test]
fn ids_accept_integral_numbers_and_numeric_strings() {
    for input in ["42", "42.0", "4.2e1", r#""42""#, r#""42.0""#] {
        assert_eq!(serde_json::from_str::<ItemId>(input).unwrap(), ItemId(42));
    }
    for id in [ItemId(i64::MIN), ItemId(42), ItemId(i64::MAX)] {
        let text = serde_json::to_string(&id).unwrap();
        assert_eq!(text, id.0.to_string());
        assert_eq!(serde_json::from_str::<ItemId>(&text).unwrap(), id);
    }
    for input in [
        "null",
        "true",
        "42.1",
        "9223372036854775808",
        "-9223372036854775809",
        r#""-9223372036854775809""#,
        "1e100",
    ] {
        assert!(serde_json::from_str::<ItemId>(input).is_err());
    }
}

#[test]
fn invalid_values_do_not_become_defaults() {
    for input in [
        r#"{"qty":-1}"#,
        r#"{"qty":65536}"#,
        r#"{"qty":1.1}"#,
        r#"{"flag":2}"#,
        r#"{"flag":"yes"}"#,
        r#"{"rate":"NaN"}"#,
        r#"{"rate":"inf"}"#,
        r#"{"rate":"1e400"}"#,
    ] {
        assert!(serde_json::from_str::<Fields>(input).is_err());
    }
}
