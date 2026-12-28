pub mod inventory;
pub mod quests;
pub mod world;

use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{EntityId, ItemId, ShopId, ShopItemId};
use inventory::Inventory;
use quests::Quests;
use world::World;

// Keep late replies separate from fresh requests after a script stops waiting.
const REPLY_RETENTION: Duration = Duration::from_secs(60);

/// The result of a particular request, shared by callers waiting on its reply.
#[derive(Clone, Debug, Default)]
pub struct Receipt(Arc<OnceLock<bool>>);

impl Receipt {
    pub fn result(&self) -> Option<bool> {
        self.0.get().copied()
    }
}

#[derive(Clone, Debug)]
struct OrderedItem {
    id: ItemId,
    listing: Option<Value>,
}

#[derive(Default)]
pub struct GameState {
    pub world: World,
    pub inventory: Inventory,
    pub quests: Quests,
}

fn id(value: &Value) -> Option<EntityId> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .map(EntityId)
}

impl GameState {
    pub fn observes(cmd: &str) -> bool {
        matches!(cmd, "loginResponse" | "initUserDatas" | "buyItem")
            || inventory::observes(cmd)
            || world::observes(cmd)
            || quests::observes(cmd)
    }

    pub fn apply(&mut self, cmd: &str, body: &Value, now: Instant) {
        if cmd == "loginResponse" {
            if matches!(body[2].as_str(), Some("1" | "true" | "True"))
                && let Some(uid) = id(&body[3]).filter(|id| id.0 > 0)
                && let Some(name) = body[4].as_str().filter(|name| !name.is_empty())
            {
                *self = Self::default();
                self.world.identify(uid, name);
            }
            return;
        }
        if cmd == "buyItem" {
            let item = self.inventory.receipt_item(body);
            let order = self
                .quests
                .settle_purchase(body, item, &mut self.world.character);
            self.inventory.buy(body, order);
            return;
        }
        self.world.apply(cmd, body, now);
        let me = self.world.player_id();
        let mine = |row: &Value| me.is_some() && id(&row["uid"]) == me;
        if cmd == "initUserDatas" {
            if let Some(row) = body["a"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| mine(row)))
            {
                self.inventory.apply_at("initUserData", row, now);
                self.quests.apply("initUserData", row);
            }
            return;
        }
        if matches!(
            cmd,
            "initUserData"
                | "equipItem"
                | "unequipItem"
                | "wearItem"
                | "unwearItem"
                | "wearLoadout"
                | "updateClass"
        ) && !mine(body)
        {
            return;
        }
        let inventory_event = self.inventory.apply_at(cmd, body, now);
        if (inventory_event || matches!(cmd, "seia" | "sAct"))
            && let Some(item) = self.world.character.item
            && let Some(bag) = self.inventory.get(inventory::Place::Bag)
            && !bag.by_id(item).any(|row| row.qty > 0)
        {
            self.world.character.set_consumable(None, now);
        }
        self.quests.apply(cmd, body);
    }

    pub fn sent(&mut self, text: &str, now: Instant) {
        let Some(xt) = text.strip_prefix("%xt%zm%") else {
            return;
        };
        let mut fields = xt.split('%');
        let (Some(command), Some(_room)) = (fields.next(), fields.next()) else {
            return;
        };
        match command {
            "cmd" if fields.next() == Some("uopref") => {
                if let (Some(key), Some(value)) =
                    (fields.next(), fields.next().and_then(|s| s.parse().ok()))
                {
                    self.quests.set_preference(key, value);
                }
            }
            "moveToCell" => {
                if let (Some(cell), Some(pad)) = (fields.next(), fields.next()) {
                    self.world.move_to_cell(cell, pad);
                }
            }
            "mv" => {
                if let (Some(x), Some(y)) = (
                    fields.next().and_then(|x| x.parse().ok()),
                    fields.next().and_then(|y| y.parse().ok()),
                ) {
                    self.world.walk(x, y);
                }
            }
            "buyItem" => {
                let mut next_id = || fields.next()?.parse().ok();
                if let (Some(item), Some(shop), Some(listing)) = (next_id(), next_id(), next_id()) {
                    // The regular client omits the quantity for a single purchase.
                    let quantity = match fields.next() {
                        None | Some("") => Some(1),
                        Some(value) => value.parse().ok().filter(|&n| n > 0),
                    };
                    self.quests.start_purchase(
                        ItemId(item),
                        ShopId(shop),
                        ShopItemId(listing),
                        quantity,
                        now,
                    );
                }
            }
            "geia" => {
                if let Some(id) = fields.nth(2).and_then(|s| s.parse().ok()).map(ItemId) {
                    self.world.character.set_consumable(Some(id), now);
                    self.inventory.set_consumable(Some(id));
                }
            }
            "removeTempItem" => {
                if let (Some(id), Some(quantity)) = (
                    fields.next().and_then(|s| s.parse().ok()),
                    fields.next().and_then(|s| s.parse().ok()),
                ) {
                    self.inventory.remove_temp(ItemId(id), quantity);
                }
            }
            _ => {}
        }
    }
}

pub(crate) const RANK_THRESHOLDS: [i64; 9] = [
    900, 3600, 10000, 22500, 44100, 78400, 129600, 202500, 302500,
];
