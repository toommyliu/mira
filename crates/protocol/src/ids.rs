use crate::flex;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

macro_rules! ids {
    ($($name:ident),* $(,)?) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(pub i64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                flex::int(d).map($name)
            }
        }
    )*};
}

ids!(
    EntityId, AreaId, ItemId, CharItemId, FactionId, QuestId, ShopId, MapItemId, ShopItemId
);

pub fn whole<T: TryFrom<i64>>(number: f64) -> Option<T> {
    if !(i64::MIN as f64..i64::MAX as f64).contains(&number) || number.fract() != 0.0 {
        return None;
    }
    T::try_from(number as i64).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonMapId(pub i32);

impl fmt::Display for MonMapId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl MonMapId {
    pub fn from_number(number: f64) -> Option<Self> {
        whole(number).map(Self)
    }

    pub fn deserialize_query<'de, D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Self::from_number(f64::deserialize(input)?)
            .ok_or_else(|| serde::de::Error::custom("invalid monster map ID"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonsterId(pub i32);

impl fmt::Display for MonsterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
