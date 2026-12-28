use std::collections::BTreeMap;
use std::sync::Arc;

use mira_protocol::{CharItemId, EntityId, ItemId, flex};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::enhancement::{Enhanced, Enhancement, EnhancementFields};
use crate::event::{Event, Place};
use crate::player::Me;
use crate::rank::rank;
use crate::shop::{Bought, ShopItem};

const GEAR_OF_DOOM: ItemId = ItemId(45739);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemDetails {
    #[serde(rename(deserialize = "sDesc"), default)]
    pub description: String,
    #[serde(rename(deserialize = "iLvl"), default, deserialize_with = "flex::int")]
    pub level: u32,
    #[serde(rename(deserialize = "iCost"), default, deserialize_with = "flex::int")]
    pub cost: u64,
    #[serde(
        rename(deserialize = "iHrs"),
        default,
        deserialize_with = "flex::opt_int"
    )]
    pub hours: Option<u32>,
    #[serde(
        rename(deserialize = "iQSindex"),
        alias = "iQSIndex",
        default,
        deserialize_with = "opt_quest_slot"
    )]
    pub quest_slot: Option<i64>,
    #[serde(
        rename(deserialize = "iQSvalue"),
        alias = "iQSValue",
        default,
        deserialize_with = "flex::int"
    )]
    pub quest_value: i64,
    #[serde(rename(deserialize = "sQuest"), default)]
    pub quest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemInfo {
    #[serde(rename(deserialize = "sName"), default)]
    pub name: String,
    #[serde(rename(deserialize = "iStk"), default, deserialize_with = "flex::int")]
    pub max_stack: u32,
    #[serde(rename(deserialize = "sType"), default)]
    pub kind: String,
    #[serde(rename(deserialize = "sES"), default)]
    pub slot: String,
    #[serde(
        rename(deserialize = "bCoins"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub coins: bool,
    #[serde(rename(deserialize = "bUpg"), default, deserialize_with = "flex::bool")]
    pub member: bool,
    #[serde(rename(deserialize = "sMeta"), default)]
    pub meta: String,
    #[serde(rename(deserialize = "sLink"), default)]
    pub link: String,
    #[serde(rename(deserialize = "sFile"), default)]
    pub file: String,
    #[serde(
        rename(deserialize = "bHouse"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub house: bool,
    #[serde(flatten)]
    pub details: ItemDetails,
}

impl ItemInfo {
    pub fn pool(&self) -> Pool {
        let meta = self.meta.trim();
        let numeric_meta = !meta.is_empty() && meta.bytes().all(|b| b.is_ascii_digit());
        match self.kind.as_str() {
            "Class" => Pool::Class,
            "House" | "Wall Item" | "Floor Item" | "Guild" => Pool::House,
            _ if self.house => Pool::House,
            "Item" if numeric_meta => Pool::Bag,
            "Item" | "Note" | "Quest Item" | "Resource" => Pool::Misc,
            _ => Pool::Bag,
        }
    }
}

fn opt_quest_slot<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(flex::opt_int::<_, i64>(d)?.filter(|&slot| slot >= 0))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WireItem")]
pub struct Item {
    pub id: ItemId,
    pub char_item_id: CharItemId,
    pub qty: u32,
    pub equipped: bool,
    pub worn: bool,
    pub enhancement: Option<Enhancement>,
    #[serde(flatten)]
    pub info: ItemInfo,
}

#[derive(Deserialize)]
struct WireItem {
    #[serde(rename = "ItemID")]
    id: ItemId,
    #[serde(rename = "CharItemID")]
    char_item_id: CharItemId,
    #[serde(rename = "iQty", deserialize_with = "flex::int")]
    qty: u32,
    #[serde(rename = "bEquip", default, deserialize_with = "flex::bool")]
    equipped: bool,
    #[serde(rename = "bWear", default, deserialize_with = "flex::bool")]
    worn: bool,
    #[serde(flatten)]
    info: ItemInfo,
    #[serde(flatten)]
    enhancement: EnhancementFields,
}

impl From<WireItem> for Item {
    fn from(wire: WireItem) -> Item {
        Item {
            id: wire.id,
            char_item_id: wire.char_item_id,
            qty: wire.qty,
            equipped: wire.equipped,
            worn: wire.worn,
            enhancement: wire.enhancement.enhancement(),
            info: wire.info,
        }
    }
}

impl Item {
    pub fn class_rank(&self) -> Option<u32> {
        (self.info.kind == "Class").then(|| rank(self.qty))
    }

    pub fn pool(&self) -> Pool {
        self.info.pool()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pool {
    Bag,
    Misc,
    Class,
    House,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TempItem {
    pub id: ItemId,
    pub qty: u32,
    #[serde(flatten)]
    pub info: ItemInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DropOffer {
    pub id: ItemId,
    pub qty: u32,
    #[serde(flatten)]
    pub info: ItemInfo,
    #[serde(serialize_with = "computed_enhancement")]
    pub(crate) enhancement: EnhancementFields,
}

fn computed_enhancement<S: serde::Serializer>(
    fields: &EnhancementFields,
    s: S,
) -> Result<S::Ok, S::Error> {
    fields.enhancement().serialize(s)
}

impl DropOffer {
    pub fn pool(&self) -> Pool {
        self.info.pool()
    }

    pub fn enhancement(&self) -> Option<Enhancement> {
        self.enhancement.enhancement()
    }
}

#[derive(Debug)]
pub struct Added {
    pub event: Event,
    pub qty: u32,
    pub new_stack: bool,
    pub coins: bool,
}

#[derive(Debug, Default)]
pub struct Inventory {
    pub items: Arc<Vec<Item>>,
    pub temp: Vec<TempItem>,
    pub drops: Vec<DropOffer>,
}

impl Inventory {
    pub fn add(&mut self, key: Option<ItemId>, added: AddedItem) -> Option<Event> {
        let id = added.id.or(key)?;
        if added.bank {
            return None;
        }
        match added.char_item_id.filter(|_| !added.temp) {
            None => {
                let (name, qty) = match self.temp.iter_mut().find(|i| i.id == id) {
                    Some(held) => {
                        // Server temp-item bursts omit or lag iQtyNow; the client always adds iQty.
                        held.qty = held.qty.saturating_add_signed(added.qty);
                        (held.info.name.clone(), held.qty)
                    }
                    None => {
                        let qty = 0u32.saturating_add_signed(added.qty);
                        let name = added.info.name.clone();
                        self.temp.push(TempItem {
                            id,
                            qty,
                            info: added.info,
                        });
                        (name, qty)
                    }
                };
                Some(Event::ItemChanged {
                    id,
                    name,
                    qty,
                    place: Place::Temp,
                })
            }
            Some(_) => Self::add_stack(&mut self.items, key, added, Place::Inventory)
                .map(|added| added.event),
        }
    }

    pub fn add_bank(
        bank: Option<&mut Arc<Vec<Item>>>,
        key: Option<ItemId>,
        added: AddedItem,
    ) -> Option<Added> {
        if let Some(bank) = bank {
            return Self::add_stack(bank, key, added, Place::Bank);
        }
        let id = added.id.or(key)?;
        let delta = added.qty.max(0).unsigned_abs();
        let qty = added.qty_now.unwrap_or(delta);
        let new_stack = delta > 0 && added.qty_now.is_none_or(|now| now <= delta);
        let coins = added.info.coins;
        Some(Added {
            event: Event::ItemChanged {
                id,
                name: added.info.name,
                qty,
                place: Place::Bank,
            },
            qty,
            new_stack,
            coins,
        })
    }

    fn add_stack(
        items: &mut Arc<Vec<Item>>,
        key: Option<ItemId>,
        added: AddedItem,
        place: Place,
    ) -> Option<Added> {
        let id = added.id.or(key)?;
        let char_item_id = added.char_item_id?;
        let existing = items.iter().position(|i| i.id == id);
        let list = Arc::make_mut(items);
        let (name, qty, new_stack, coins) = match existing {
            Some(at) => {
                let held = &mut list[at];
                held.qty = added
                    .qty_now
                    .unwrap_or(held.qty.saturating_add_signed(added.qty));
                (held.info.name.clone(), held.qty, false, held.info.coins)
            }
            None => {
                let qty = added
                    .qty_now
                    .unwrap_or(0u32.saturating_add_signed(added.qty));
                let name = added.info.name.clone();
                let coins = added.info.coins;
                list.push(Item {
                    id,
                    char_item_id,
                    qty,
                    equipped: false,
                    worn: false,
                    enhancement: added.enhancement.enhancement(),
                    info: added.info,
                });
                (name, qty, true, coins)
            }
        };
        Some(Added {
            event: Event::ItemChanged {
                id,
                name,
                qty,
                place,
            },
            qty,
            new_stack,
            coins,
        })
    }

    pub fn offer(&mut self, key: Option<ItemId>, offered: AddedItem) -> Option<Event> {
        let id = offered.id.or(key)?;
        let qty = offered.qty.max(1).unsigned_abs();
        let event = Event::DropOffered {
            id,
            name: offered.info.name.clone(),
            qty,
        };
        match self.drops.iter_mut().find(|d| d.id == id) {
            Some(offer) => offer.qty = offer.qty.saturating_add(qty),
            None => self.drops.push(DropOffer {
                id,
                qty,
                info: offered.info,
                enhancement: offered.enhancement,
            }),
        }
        Some(event)
    }

    pub fn pick(&mut self, picked: Picked, bank: Option<&mut Arc<Vec<Item>>>) -> Option<Added> {
        if !picked.ok {
            return None;
        }
        let offer = self
            .drops
            .iter()
            .position(|d| d.id == picked.id)
            .map(|at| self.drops.remove(at));
        let (target, place) = if picked.bank {
            let Some(bank) = bank else {
                let offer = offer?;
                let qty = picked.qty_now.unwrap_or(picked.qty);
                let new_stack =
                    picked.qty > 0 && picked.qty_now.is_none_or(|now| now <= picked.qty);
                let coins = offer.info.coins;
                return Some(Added {
                    event: Event::ItemChanged {
                        id: picked.id,
                        name: offer.info.name,
                        qty,
                        place: Place::Bank,
                    },
                    qty,
                    new_stack,
                    coins,
                });
            };
            (bank, Place::Bank)
        } else {
            (&mut self.items, Place::Inventory)
        };
        let existing = target.iter().position(|i| i.id == picked.id);
        let (name, qty, new_stack, coins) = if let Some(at) = existing {
            let held = &mut Arc::make_mut(target)[at];
            held.qty = picked
                .qty_now
                .unwrap_or_else(|| held.qty.saturating_add(picked.qty));
            (held.info.name.clone(), held.qty, false, held.info.coins)
        } else if let (Some(offer), Some(char_item_id)) = (offer, picked.char_item_id) {
            let qty = picked.qty_now.unwrap_or(picked.qty);
            let name = offer.info.name.clone();
            let coins = offer.info.coins;
            Arc::make_mut(target).push(Item {
                id: offer.id,
                char_item_id,
                qty,
                equipped: false,
                worn: false,
                enhancement: picked.enhancement.or(offer.enhancement).enhancement(),
                info: offer.info,
            });
            (name, qty, true, coins)
        } else {
            return None;
        };
        Some(Added {
            event: Event::ItemChanged {
                id: picked.id,
                name,
                qty,
                place,
            },
            qty,
            new_stack,
            coins,
        })
    }

    pub fn turn_in(&mut self, turned_in: &TurnIn) -> Vec<Event> {
        let mut events = Vec::new();
        for (id, qty) in turned_in.items.split(',').filter_map(|pair| {
            let (id, qty) = pair.split_once(':')?;
            Some((ItemId(id.parse().ok()?), qty.parse().ok()?))
        }) {
            if let Some(at) = self.items.iter().position(|i| i.id == id) {
                events.push(take(Arc::make_mut(&mut self.items), at, qty));
            } else if let Some(at) = self.temp.iter().position(|i| i.id == id) {
                let held = &mut self.temp[at];
                held.qty = held.qty.saturating_sub(qty);
                events.push(Event::ItemChanged {
                    id,
                    name: held.info.name.clone(),
                    qty: held.qty,
                    place: Place::Temp,
                });
                if held.qty == 0 {
                    self.temp.remove(at);
                }
            }
        }
        events
    }

    pub fn buy(
        items: &mut Arc<Vec<Item>>,
        listed: &ShopItem,
        bought: &Bought,
        place: Place,
    ) -> Option<Event> {
        let existing = items.iter().position(|i| i.id == listed.id);
        let qty = match existing {
            Some(at) => {
                let held = &mut Arc::make_mut(items)[at];
                held.qty = held.qty.saturating_add(bought.qty);
                held.qty
            }
            None => {
                let char_item_id = bought.char_item_id?;
                Arc::make_mut(items).push(Item {
                    id: listed.id,
                    char_item_id,
                    qty: bought.qty,
                    equipped: false,
                    worn: false,
                    enhancement: listed.enhancement.enhancement(),
                    info: listed.info.clone(),
                });
                bought.qty
            }
        };
        Some(Event::ItemChanged {
            id: listed.id,
            name: listed.info.name.clone(),
            qty,
            place,
        })
    }

    pub fn apply_enhancement(&mut self, enhanced: &Enhanced) -> bool {
        if !enhanced.ok || enhanced.apply(None).is_none() {
            return false;
        }
        if !self.items.iter().any(|item| enhanced.targets(item.id)) {
            return true;
        }
        for item in Arc::make_mut(&mut self.items).iter_mut() {
            if enhanced.targets(item.id) {
                item.enhancement = enhanced.apply(item.enhancement.as_ref());
            }
        }
        true
    }

    pub fn set_consumable(&mut self, slotted: Option<ItemId>) {
        let changes = self.items.iter().any(|item| {
            item.info.kind.eq_ignore_ascii_case("item")
                && !item.info.link.eq_ignore_ascii_case("none")
                && item.equipped != (Some(item.id) == slotted)
        });
        if !changes {
            return;
        }
        for item in Arc::make_mut(&mut self.items) {
            if item.info.kind.eq_ignore_ascii_case("item")
                && !item.info.link.eq_ignore_ascii_case("none")
            {
                item.equipped = Some(item.id) == slotted;
            }
        }
    }

    pub fn full_for_purchase(&self, listing: &ShopItem, qty: u32, me: &Me) -> bool {
        let pool = listing.pool();
        let freed = self.freed_by(listing, qty, pool);
        no_room(&self.items, listing.id, pool, me, freed)
    }

    fn freed_by(&self, listing: &ShopItem, qty: u32, pool: Pool) -> usize {
        if self.items.iter().any(|i| i.id == listing.id) {
            return 0;
        }
        let held = |id: ItemId| self.items.iter().find(|i| i.id == id && i.pool() == pool);
        let sets = u64::from((qty / listing.qty.max(1)).max(1));
        listing
            .bundle_costs()
            .into_iter()
            .filter(|&(id, per_bundle, in_merge)| {
                let need = per_bundle.saturating_mul(sets);
                id != GEAR_OF_DOOM
                    && held(id).is_some_and(|item| {
                        (in_merge && item.info.slot == "ar") || u64::from(item.qty) <= need
                    })
            })
            .count()
    }

    pub fn sell(&mut self, sold: &Sold) -> Option<Event> {
        if !sold.ok {
            return None;
        }
        let at = self
            .items
            .iter()
            .position(|i| i.char_item_id == sold.char_item_id)?;
        Some(take(Arc::make_mut(&mut self.items), at, sold.qty))
    }

    pub fn remove(&mut self, removed: &Removed) -> Option<Event> {
        if removed.bank {
            return None;
        }
        let at = self
            .items
            .iter()
            .position(|i| i.char_item_id == removed.char_item_id)?;
        let qty = removed
            .qty_now
            .map_or(removed.qty, |now| self.items[at].qty.saturating_sub(now));
        Some(take(Arc::make_mut(&mut self.items), at, qty))
    }

    pub fn wear(&mut self, id: ItemId, on: bool) {
        let Some(slot) = self
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.info.slot.clone())
        else {
            return;
        };
        let changes = self.items.iter().any(|item| {
            (item.id == id && item.equipped != on)
                || (on && item.id != id && item.info.slot == slot && item.equipped)
        });
        if !changes {
            return;
        }
        for item in Arc::make_mut(&mut self.items).iter_mut() {
            if item.id == id {
                item.equipped = on;
            } else if on && item.info.slot == slot {
                item.equipped = false;
            }
        }
    }

    pub fn set_worn(&mut self, id: ItemId, on: bool) {
        let Some(slot) = self
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.info.slot.clone())
        else {
            return;
        };
        let changes = self.items.iter().any(|item| {
            (item.id == id && item.worn != on)
                || (on && item.id != id && item.info.slot == slot && item.worn)
        });
        if !changes {
            return;
        }
        for item in Arc::make_mut(&mut self.items).iter_mut() {
            if item.id == id {
                item.worn = on;
            } else if on && item.info.slot == slot {
                item.worn = false;
            }
        }
    }

    pub fn unwear_slot(&mut self, slot: &str) {
        if !self.items.iter().any(|i| i.info.slot == slot && i.worn) {
            return;
        }
        for item in Arc::make_mut(&mut self.items)
            .iter_mut()
            .filter(|i| i.info.slot == slot)
        {
            item.worn = false;
        }
    }

    pub fn set_class_points(&mut self, points: u32) {
        if let Some(at) = self
            .items
            .iter()
            .position(|i| i.info.slot == "ar" && i.equipped && i.qty != points)
        {
            Arc::make_mut(&mut self.items)[at].qty = points;
        }
    }
}

fn take(items: &mut Vec<Item>, at: usize, qty: u32) -> Event {
    let item = &mut items[at];
    item.qty = item.qty.saturating_sub(qty);
    let gone = item.qty == 0 || item.info.kind == "Class";
    let event = Event::ItemChanged {
        id: item.id,
        name: item.info.name.clone(),
        qty: if gone { 0 } else { item.qty },
        place: Place::Inventory,
    };
    if gone {
        items.remove(at);
    }
    event
}

#[derive(Deserialize)]
pub struct LoadInventory {
    #[serde(default)]
    pub items: Vec<Value>,
    #[serde(default)]
    pub hitems: Vec<Value>,
    #[serde(rename = "bankCount", default, deserialize_with = "flex::int")]
    pub bank_count: u32,
    #[serde(default)]
    pub factions: Vec<Value>,
}

#[derive(Deserialize)]
pub struct AddedItems {
    #[serde(default, deserialize_with = "added_items")]
    pub items: Vec<(Option<ItemId>, AddedItem)>,
}

fn added_items<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<(Option<ItemId>, AddedItem)>, D::Error> {
    let value = Value::deserialize(d)?;
    flex::keyed_rows(&value)
        .into_iter()
        .map(|(key, row)| {
            AddedItem::deserialize(row)
                .map(|item| (key.map(ItemId), item))
                .map_err(serde::de::Error::custom)
        })
        .collect()
}

#[derive(Deserialize)]
pub struct AddedItem {
    #[serde(rename = "ItemID", default)]
    id: Option<ItemId>,
    #[serde(rename = "CharItemID", default)]
    char_item_id: Option<CharItemId>,
    #[serde(rename = "iQty", default, deserialize_with = "flex::int")]
    qty: i32,
    #[serde(rename = "iQtyNow", default, deserialize_with = "flex::opt_int")]
    qty_now: Option<u32>,
    #[serde(flatten)]
    info: ItemInfo,
    #[serde(flatten)]
    enhancement: EnhancementFields,
    #[serde(rename = "bBank", default, deserialize_with = "flex::bool")]
    pub bank: bool,
    #[serde(rename = "bTemp", default, deserialize_with = "flex::bool")]
    temp: bool,
}

#[derive(Deserialize)]
pub struct TurnIn {
    #[serde(rename = "sItems", default)]
    items: String,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
pub struct Sold {
    #[serde(rename = "bSuccess", default = "yes", deserialize_with = "flex::bool")]
    pub ok: bool,
    #[serde(rename = "CharItemID")]
    pub char_item_id: CharItemId,
    #[serde(rename = "iQty", deserialize_with = "flex::int")]
    pub qty: u32,
    #[serde(rename = "intAmount", default, deserialize_with = "flex::int")]
    pub amount: u64,
    #[serde(rename = "bCoins", default, deserialize_with = "flex::bool")]
    pub coins: bool,
}

#[derive(Deserialize)]
pub struct Removed {
    #[serde(rename = "CharItemID")]
    char_item_id: CharItemId,
    #[serde(rename = "iQty", default = "one", deserialize_with = "flex::int")]
    qty: u32,
    #[serde(rename = "iQtyNow", default, deserialize_with = "flex::opt_int")]
    qty_now: Option<u32>,
    #[serde(rename = "bBank", default, deserialize_with = "flex::bool")]
    bank: bool,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
pub struct Picked {
    #[serde(rename = "bSuccess", deserialize_with = "flex::bool")]
    pub ok: bool,
    #[serde(rename = "ItemID")]
    pub id: ItemId,
    #[serde(rename = "CharItemID", default)]
    char_item_id: Option<CharItemId>,
    #[serde(rename = "iQty", default, deserialize_with = "flex::int")]
    pub qty: u32,
    #[serde(rename = "iQtyNow", default, deserialize_with = "flex::opt_int")]
    qty_now: Option<u32>,
    #[serde(rename = "bBank", default, deserialize_with = "flex::bool")]
    pub bank: bool,
    #[serde(flatten)]
    enhancement: EnhancementFields,
}

#[derive(Deserialize)]
pub struct Worn {
    pub uid: EntityId,
    #[serde(rename = "ItemID")]
    pub id: ItemId,
    #[serde(rename = "success", default = "yes", deserialize_with = "flex::bool")]
    pub ok: bool,
}

#[derive(Deserialize)]
pub struct Loadout {
    pub uid: EntityId,
    #[serde(default)]
    pub costume: BTreeMap<String, CostumePiece>,
}

#[derive(Deserialize)]
pub struct CostumePiece {
    #[serde(rename = "ItemID")]
    pub id: ItemId,
}

pub fn no_room(items: &[Item], id: ItemId, pool: Pool, me: &Me, freed: usize) -> bool {
    let used = |pool| items.iter().filter(|i| i.pool() == pool).count();
    let owned = items.iter().find(|i| i.id == id);
    let stacks = owned.is_some_and(|i| i.qty < i.info.max_stack);
    let room = me.bag_slots as usize + freed;
    match pool {
        Pool::Class => false,
        Pool::House => used(Pool::House) >= me.house_slots as usize,
        Pool::Misc => !stacks && owned.is_none() && used(Pool::Misc) >= room,
        Pool::Bag => !stacks && used(Pool::Bag) >= room,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn inventory(items: Value) -> Inventory {
        Inventory {
            items: Arc::new(serde_json::from_value(items).unwrap()),
            ..Inventory::default()
        }
    }

    fn listing(item: Value) -> ShopItem {
        let mut base =
            json!({"ShopItemID": 1, "ItemID": 500, "sName": "Buy", "iQty": 1, "iStk": 1});
        base.as_object_mut()
            .unwrap()
            .extend(item.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn me(bag: u32, house: u32) -> Me {
        Me {
            bag_slots: bag,
            house_slots: house,
            ..Me::default()
        }
    }

    #[test]
    fn temporary_items_preserve_metadata_and_add_deltas_over_lagging_qty_now() {
        let mut inv = Inventory::default();
        let first = serde_json::from_value(json!({
            "ItemID": 6, "sName": "Temp Dust", "iQty": 1, "iQtyNow": 1, "bTemp": 1,
            "sDesc": "A temporary material.", "sType": "Quest Item", "sMeta": "quest",
            "sES": "None", "bCoins": 1, "iQSIndex": 4, "iQSValue": 2
        }))
        .unwrap();
        let second = serde_json::from_value(json!({
            "ItemID": 6, "sName": "Temp Dust", "iQty": 2, "iQtyNow": 1, "bTemp": 1
        }))
        .unwrap();
        inv.add(Some(ItemId(6)), first).unwrap();
        inv.add(Some(ItemId(6)), second).unwrap();
        assert_eq!(inv.temp[0].qty, 3);
        let value = serde_json::to_value(&inv.temp[0]).unwrap();
        assert_eq!(value["description"], "A temporary material.");
        assert_eq!(value["quest_slot"], 4);
        assert_eq!(value["quest_value"], 2);
        assert_eq!(value["kind"], "Quest Item");
        assert_eq!(value["meta"], "quest");
        assert_eq!(value["coins"], true);
    }

    #[test]
    fn added_items_accept_both_object_maps_and_arrays() {
        let from_map: AddedItems = serde_json::from_value(json!({
            "items": {"6": {"sName": "Dust", "iQty": 1, "bTemp": 1}}
        }))
        .unwrap();
        let from_arr: AddedItems = serde_json::from_value(json!({
            "items": [{"ItemID": 6, "sName": "Dust", "iQty": 2, "bTemp": 1}]
        }))
        .unwrap();
        let mut inv = Inventory::default();
        for (key, item) in from_map.items.into_iter().chain(from_arr.items) {
            inv.add(key, item).unwrap();
        }
        assert_eq!(inv.temp[0].id, ItemId(6));
        assert_eq!(inv.temp[0].qty, 3);
    }

    #[test]
    fn buy_preserves_listing_description_and_full_enhancement() {
        let listed = listing(json!({
            "ItemID": 77, "sName": "Sword", "sDesc": "Sharp", "sES": "Weapon", "iQSindex": -1,
            "EnhID": 5, "EnhLvl": 100, "EnhPatternID": 9, "ProcID": 2
        }));
        let bought: Bought =
            serde_json::from_value(json!({"bitSuccess": 1, "CharItemID": 99, "iQty": 1})).unwrap();
        let mut items = Arc::new(Vec::new());
        Inventory::buy(&mut items, &listed, &bought, Place::Inventory).unwrap();
        assert_eq!(items[0].info.details.description, "Sharp");
        assert_eq!(items[0].info.details.quest_slot, None);
        assert_eq!(
            items[0]
                .enhancement
                .as_ref()
                .and_then(|e| e.name(&Default::default()))
                .as_deref(),
            Some("Lucky, Spiral Carve")
        );
        let loaded: Item = serde_json::from_value(json!({
            "ItemID": 77, "CharItemID": 99, "sName": "Sword", "iQty": 1, "iQSindex": -1
        }))
        .unwrap();
        assert_eq!(loaded.info.details.quest_slot, None);
    }

    #[test]
    fn set_worn_keeps_shared_inventory_when_already_worn() {
        let mut inv = inventory(json!([
            {"ItemID": 1, "CharItemID": 1, "sName": "Helm", "iQty": 1, "sES": "he", "bWear": 1}
        ]));
        let snapshot = Arc::clone(&inv.items);
        inv.set_worn(ItemId(1), true);
        assert!(Arc::ptr_eq(&inv.items, &snapshot));
    }

    #[test]
    fn apply_enhancement_updates_items_even_when_reply_omits_enh_id() {
        let mut inv = inventory(json!([
            {"ItemID": 5, "CharItemID": 50, "sName": "Sword", "iQty": 1, "sES": "Weapon",
             "EnhID": 7, "EnhLvl": 80, "EnhPID": 9, "ProcID": 2}
        ]));
        let reply: Enhanced = serde_json::from_value(json!({
            "ItemIDs": [5], "EnhPID": 10, "ProcID": 0, "EnhLvl": 100
        }))
        .unwrap();
        assert!(inv.apply_enhancement(&reply));
        let enh = inv.items[0].enhancement.as_ref().unwrap();
        assert_eq!(enh.id, 7);
        assert_eq!(enh.level, 100);
        assert_eq!(enh.pattern, 10);
        assert_eq!(enh.proc_id, 0);
    }

    #[test]
    fn a_merge_purchase_counts_the_slots_its_inputs_free() {
        let held = |id: i64, kind: &str, qty: u32, slot: &str| {
            json!({"ItemID": id, "CharItemID": id, "sName": "Held", "iQty": qty, "iStk": 99,
                   "sType": kind, "sES": slot})
        };
        let full_bag = inventory(json!([
            held(1, "Axe", 1, "Weapon"),
            held(2, "Axe", 1, "Weapon")
        ]));
        let axe = listing(json!({"sType": "Axe"}));
        assert!(full_bag.full_for_purchase(&axe, 1, &me(2, 0)));
        assert!(!full_bag.full_for_purchase(&listing(json!({"sType": "Class"})), 1, &me(2, 0)));
        let stacking = listing(json!({"ItemID": 1, "sType": "Axe"}));
        assert!(!full_bag.full_for_purchase(&stacking, 1, &me(2, 0)));
        let consumes = |id: i64, qty: u32| {
            listing(json!({"sType": "Axe", "turnin": [{"ItemID": id, "iQty": qty}]}))
        };
        assert!(!full_bag.full_for_purchase(&consumes(1, 1), 1, &me(2, 0)));
        let kept = inventory(json!([
            held(45739, "Axe", 1, "Weapon"),
            held(2, "Axe", 1, "Weapon")
        ]));
        assert!(kept.full_for_purchase(&consumes(45739, 1), 1, &me(2, 0)));
        let worn = inventory(json!([
            held(1, "Axe", 5, "ar"),
            held(2, "Axe", 1, "Weapon")
        ]));
        assert!(!worn.full_for_purchase(&consumes(1, 1), 1, &me(2, 0)));
        let misc = inventory(json!([held(3, "Item", 1, "None")]));
        let gem = listing(json!({"sType": "Item"}));
        assert!(misc.full_for_purchase(&gem, 1, &me(1, 0)));
        let house = inventory(json!([held(4, "Wall Item", 1, "hi")]));
        let rug = listing(json!({"ItemID": 4, "sType": "Floor Item"}));
        assert!(house.full_for_purchase(&rug, 1, &me(5, 1)));
        assert!(!house.full_for_purchase(&rug, 1, &me(5, 2)));
    }
}
