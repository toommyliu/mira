use super::{Value, decode::Decode};

macro_rules! actions {
    ($($action:ident => $name:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum GameAction {
            $($action),*
        }

        impl From<GameAction> for Value {
            fn from(action: GameAction) -> Self {
                match action {
                    $(GameAction::$action => $name.into()),*
                }
            }
        }

        impl Decode for GameAction {
            const EXPECTED: &'static str = "a game action";

            fn decode(value: Value) -> Result<Self, Value> {
                let Value::String(name) = &value else { return Err(value) };
                match name.as_str() {
                    $($name => Ok(Self::$action),)*
                    _ => Err(value),
                }
            }
        }
    };
}

actions! {
    AcceptQuest => "acceptQuest",
    BuyItem => "buyItem",
    EquipItem => "equipItem",
    EquipLoadout => "equipLoadout",
    GetMapItem => "getMapItem",
    LoadHairShop => "loadHairShop",
    LoadShop => "loadShop",
    Rest => "rest",
    SellItem => "sellItem",
    Tfer => "tfer",
    TryQuestComplete => "tryQuestComplete",
    UnequipItem => "unequipItem",
    WearItem => "wearItem",
    WearLoadout => "wearLoadout",
}
