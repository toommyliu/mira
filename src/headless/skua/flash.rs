use super::super::{Login, combat::SLOTS, inventory::bag, items::house};
use super::*;
use crate::bridge::{FlashBackend, GameAction};
use std::collections::BTreeMap;

enum Root {
    Bag,
    House,
    Bank,
    Factions,
    Quests,
    Shop,
    Skills,
    Servers,
    Lock(GameAction),
}

impl Root {
    fn parse(path: &str) -> Option<Self> {
        Some(match path {
            "world.myAvatar.items" => Self::Bag,
            "world.myAvatar.houseitems" => Self::House,
            "world.bankinfo.items" => Self::Bank,
            "world.myAvatar.factions" => Self::Factions,
            "world.questTree" => Self::Quests,
            "world.shopinfo" => Self::Shop,
            "world.actions.active" => Self::Skills,
            "serialCmd.servers" => Self::Servers,
            _ => Self::Lock(GameAction::named(path.strip_prefix("world.lock.")?)?),
        })
    }
}

impl FlashBackend for ProtocolBackend<'_> {
    fn call_game_function(&self, _: String, _: Vec<Value>) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn call_game_function0(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_array_object(&self, _: String, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_game_object(&self, path: String) -> Result<Option<String>> {
        let root = Root::parse(&path).ok_or(BridgeError::Unsupported(self.callback))?;
        self.read(|w| match root {
            Root::Bag => self.json(bag(w).map(rows::item).collect::<Vec<_>>()),
            Root::House => self.json(house(w).map(rows::item).collect::<Vec<_>>()),
            Root::Bank => self.json(w.inventory.bank.iter().map(rows::item).collect::<Vec<_>>()),
            Root::Factions => self.json(
                w.inventory
                    .factions
                    .iter()
                    .map(rows::faction)
                    .collect::<Vec<_>>(),
            ),
            Root::Quests => self.json(
                w.quests
                    .values()
                    .map(|q| (q.id.0, rows::quest(q, rows::status(w, q))))
                    .collect::<BTreeMap<_, _>>(),
            ),
            Root::Shop => self.json(w.shop.as_ref().map(rows::shop)),
            Root::Skills => self.json(
                SLOTS
                    .into_iter()
                    .filter_map(|slot| w.skills.active.get(slot).map(|s| rows::skill(slot, s)))
                    .collect::<Vec<_>>(),
            ),
            Root::Servers => match &*self.session.login.borrow() {
                Login::Selecting(ticket) | Login::Selected(ticket) => {
                    self.json(ticket.servers.iter().map(rows::server).collect::<Vec<_>>())
                }
                _ => self.json([] as [(); 0]),
            },
            Root::Lock(action) => self.json(rows::Lock {
                ts: self
                    .connection()
                    .map_or(0, |link| link.client.lock_started(action)),
                cd: action.cooldown_ms(),
            }),
        })
    }

    fn get_game_object_key(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_game_object_s(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_null(&self, _: String) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn select_array_objects(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_array_object(&self, _: String, _: i32, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_game_object(&self, _: String, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn set_game_object_key(&self, _: String, _: String, _: Value) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }
}
