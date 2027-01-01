use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! ids {
    ($($id:ident),* $(,)?) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $id(#[serde(deserialize_with = "crate::flex::int")] pub i64);

        impl fmt::Display for $id {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    )*};
}

ids!(
    EntityId, AreaId, MonMapId, MonId, ItemId, CharItemId, FactionId, QuestId, ShopId, ShopItemId,
    MapItemId,
);
