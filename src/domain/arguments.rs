use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{name_key, same_name};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(crate) struct Name(String);

impl Name {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn key(&self) -> String {
        name_key(&self.0)
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        same_name(&self.0, name)
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Self {
        Self(name.trim().to_owned())
    }
}

impl From<String> for Name {
    fn from(name: String) -> Self {
        name.as_str().into()
    }
}

impl From<Name> for String {
    fn from(name: Name) -> Self {
        name.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "i32")]
pub(crate) struct Wanted(i32);

impl Wanted {
    pub(crate) fn needed(self) -> Option<i32> {
        (self.0 > 0).then_some(self.0)
    }
}

impl Default for Wanted {
    fn default() -> Self {
        Self(1)
    }
}

impl From<i32> for Wanted {
    fn from(quantity: i32) -> Self {
        Self(quantity)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "u64")]
pub(crate) struct Millis(u64);

impl Millis {
    pub(crate) fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl TryFrom<f64> for Millis {
    type Error = String;

    fn try_from(millis: f64) -> Result<Self, Self::Error> {
        if millis.is_finite() && millis >= 0.0 {
            Ok(Self(millis.ceil() as u64))
        } else {
            Err(format!("{millis} isn't a duration in milliseconds"))
        }
    }
}

impl From<u64> for Millis {
    fn from(millis: u64) -> Self {
        Self(millis)
    }
}

impl From<Millis> for u64 {
    fn from(millis: Millis) -> Self {
        millis.0
    }
}

impl From<Millis> for Duration {
    fn from(millis: Millis) -> Self {
        Duration::from_millis(millis.0)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_ignore_case_and_outer_space() {
        let name: Name = serde_json::from_value(json!(" Élan Blade\t")).unwrap();
        assert_eq!(serde_json::to_value(&name).unwrap(), json!("Élan Blade"));
        assert_eq!(name.key(), "élan blade");
        for (other, matches) in [
            ("ÉLAN BLADE", true),
            ("  élan blade ", true),
            ("Élan  Blade", false),
            ("", false),
        ] {
            assert_eq!(name.matches(other), matches, "{other:?}");
        }
    }

    #[test]
    fn only_a_positive_quantity_is_needed() {
        for (quantity, needed) in [
            (json!(2), Some(2)),
            (json!(1), Some(1)),
            (json!(0), None),
            (json!(-1), None),
            (json!(i32::MIN), None),
        ] {
            let wanted: Wanted = serde_json::from_value(quantity).unwrap();
            assert_eq!(wanted.needed(), needed, "{wanted:?}");
        }
        assert_eq!(Wanted::default().needed(), Some(1));
    }

    #[test]
    fn milliseconds_round_up_and_reject_negatives() {
        for (millis, whole) in [(json!(0), 0), (json!(1.2), 2), (json!(1500), 1500)] {
            let parsed: Millis = serde_json::from_value(millis).unwrap();
            assert_eq!(Duration::from(parsed), Duration::from_millis(whole));
            assert_eq!(serde_json::to_value(parsed).unwrap(), json!(whole));
        }
        assert!(serde_json::from_value::<Millis>(json!(-0.5)).is_err());
        assert!(Millis::try_from(f64::INFINITY).is_err());
        assert!(Millis::try_from(f64::NAN).is_err());
    }
}
