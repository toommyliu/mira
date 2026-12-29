use super::{Value, decode::Decode};

macro_rules! actions {
    ($($action:ident => $name:literal, $ms:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum GameAction {
            $($action),*
        }

        impl GameAction {
            pub(crate) const COUNT: usize = [$($name),*].len();

            pub(crate) fn cooldown_ms(self) -> i64 {
                match self {
                    $(Self::$action => $ms),*
                }
            }

            pub(crate) fn named(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$action),)*
                    _ => None,
                }
            }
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
                Self::named(name).ok_or(value)
            }
        }
    };
}

actions! {
    AcceptQuest => "acceptQuest", 1000,
    AddLoadout => "addLoadout", 1500,
    BuyItem => "buyItem", 1000,
    DoIA => "doIA", 1000,
    DungeonMTC => "dungeonMTC", 1000,
    DungeonQueue => "dungeonQueue", 5000,
    DungeonRejoin => "dungeonRejoin", 5000,
    EquipItem => "equipItem", 1500,
    EquipLoadout => "equipLoadout", 3000,
    FriendshipChoice => "friendshipChoice", 1000,
    FriendshipGift => "friendshipGift", 1500,
    FriendshipInfo => "friendshipInfo", 1500,
    FriendshipStats => "friendshipStats", 3000,
    FriendshipTalk => "friendshipTalk", 1000,
    GetMapItem => "getMapItem", 1000,
    LoadEnhShop => "loadEnhShop", 3000,
    LoadHairShop => "loadHairShop", 3000,
    LoadShop => "loadShop", 3000,
    RemoveLoadout => "removeLoadout", 1500,
    Rest => "rest", 1900,
    SellItem => "sellItem", 1000,
    Tfer => "tfer", 3000,
    TryQuestComplete => "tryQuestComplete", 1250,
    UnequipItem => "unequipItem", 1500,
    UnwearItem => "unwearItem", 1500,
    WearItem => "wearItem", 1500,
    WearLoadout => "wearLoadout", 3000,
    Who => "who", 3000,
}
