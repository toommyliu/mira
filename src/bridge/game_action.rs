use super::Value;

// The bridge exports these names to Flash. Lite also reads them back from
// world.isActionAvailable and from the command in a SmartFox packet.
macro_rules! actions {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum GameAction {
            $($variant),+
        }

        impl GameAction {
            pub(crate) fn named(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl From<GameAction> for Value {
            fn from(action: GameAction) -> Self {
                let name = match action {
                    $(GameAction::$variant => $name,)+
                };
                Value::String(name.to_owned())
            }
        }
    }
}

actions! {
    AcceptQuest => "acceptQuest",
    BuyItem => "buyItem",
    DoIa => "doIA",
    EquipItem => "equipItem",
    EquipLoadout => "equipLoadout",
    GetMapItem => "getMapItem",
    GetQuests => "getQuests",
    LoadEnhShop => "loadEnhShop",
    LoadHairShop => "loadHairShop",
    LoadShop => "loadShop",
    Rest => "rest",
    SellItem => "sellItem",
    Tfer => "tfer",
    TryQuestComplete => "tryQuestComplete",
    UnequipItem => "unequipItem",
    WearItem => "wearItem",
    WearLoadout => "wearLoadout",
    Who => "who",
}
