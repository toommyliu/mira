mod space;
pub(super) use space::Materials;
mod stacks;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use serde_json::Value;

use super::{OrderedItem, REPLY_RETENTION, Receipt};
use crate::{
    CharItemId, EquipmentSlot, ItemId,
    diagnostic::RowErrors,
    flex,
    packet::{
        Packet,
        inventory::{GetDropPacket, REPLY_TIMEOUT},
    },
};
use Place::*;
pub use stacks::{Pool, Stack, Stacks};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Bag,
    Temp,
    House,
    Bank,
    Drops,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BankSnapshot(u64);

// A first HTTP load can overlap awards or removals whose starting quantity is
// still unknown. Apply those receipts in order, then overlay known socket state.
#[derive(Debug, Default)]
struct BankChanges {
    touched: HashSet<(ItemId, Option<CharItemId>)>,
    pending: Vec<BankReceipt>,
}

#[derive(Debug)]
struct BankReceipt {
    id: Option<ItemId>,
    character: Option<CharItemId>,
    delta: i64,
    remaining: Option<i64>,
    award: Option<Stack>,
}

impl BankReceipt {
    fn matches(&self, id: ItemId, character: Option<CharItemId>) -> bool {
        match (self.character, character) {
            (Some(known), Some(incoming)) => known == incoming,
            _ => self.id == Some(id),
        }
    }

    fn apply(self, bank: &mut Stacks) {
        let id = self
            .id
            .or_else(|| Some(bank.by_char_id(self.character?)?.id));
        let pos = id.and_then(|id| bank.update_position(id, self.character));
        let prior = pos.map_or(0, |pos| bank.rows[&pos].qty);
        let qty = self
            .remaining
            .unwrap_or_else(|| prior.saturating_add(self.delta));
        if let Some(pos) = pos {
            if qty <= 0 {
                bank.take(pos);
            } else if let Some(item) = self.award {
                bank.patch(pos, item.wire(), qty);
            } else {
                bank.rows.get_mut(&pos).unwrap().set_qty(qty);
            }
        } else if let Some(mut item) = self.award
            && qty > 0
        {
            item.set_qty(qty);
            bank.push(item);
        }
    }
}

const MAX_PICKUPS: usize = 64;

#[derive(Debug)]
struct Pickup {
    sent: Instant,
    attempts: Vec<Instant>,
    receipt: Receipt,
    // A success closes the offer, but a retry can still have a reply due.
    quantity: Option<i64>,
}

impl Pickup {
    fn expire(&mut self, now: Instant) {
        self.attempts
            .retain(|sent| now.saturating_duration_since(*sent) < REPLY_RETENTION);
    }

    fn pending(&self, now: Instant) -> bool {
        self.quantity.is_some() && now.saturating_duration_since(self.sent) < REPLY_TIMEOUT
    }
}

#[derive(Debug, Default)]
pub struct Inventory {
    stacks: [Stacks; 5],
    pickups: HashMap<ItemId, Pickup>,
    // Quest and monster definitions can be the only source of names on a sparse award.
    templates: HashMap<ItemId, Value>,
    loaded: bool,
    bank_loaded: bool,
    // A bank removal can identify the character stack before we know its ItemID.
    unresolved_bank: HashMap<CharItemId, Option<ItemId>>,
    snapshot: BankSnapshot,
    bank_changes: Option<BankChanges>,
    bag_slots: Option<i64>,
    bank_slots: Option<i64>,
    house_slots: Option<i64>,
    bank_count: Option<i64>,
    level: Option<i64>,
    member: Option<bool>,
}

pub fn observes(cmd: &str) -> bool {
    cmd == GetDropPacket::CMD || handler(cmd).is_some()
}

type Handler = fn(&mut Inventory, &Value);

fn handler(cmd: &str) -> Option<Handler> {
    Some(match cmd {
        "loadInventoryBig" => Inventory::load,
        "initUserData" | "levelUp" => Inventory::user_data,
        "buyBagSlots" => |inv, row| add_slots(&mut inv.bag_slots, row),
        "buyHouseSlots" => |inv, row| add_slots(&mut inv.house_slots, row),
        "buyBankSlots" => |inv, row| add_slots(&mut inv.bank_slots, row),
        "Wheel" => Inventory::wheel,
        "addItems" | "powerGem" | "forceAddItem" => Inventory::add_items,
        "getQuests" | "getQuests2" => Inventory::quest_items,
        "monsterDrops" => |inv, row| inv.remember(&row["items"]),
        "turnIn" => Inventory::turn_in,
        "sellItem" | "removeItem" => Inventory::remove,
        "addGoldExp" => |inv, row| inv.class_points(row, true),
        "updateClass" => |inv, row| inv.class_points(row, false),
        "loadBank" => Inventory::load_bank_packet,
        "bankFromInv" => Inventory::deposit,
        "bankToInv" => Inventory::withdraw,
        "bankSwapInv" => Inventory::swap,
        "dropItem" => Inventory::offer,
        "equipItem" => |inv, row| inv.equipment(row, "bEquip", true),
        "unequipItem" => |inv, row| inv.equipment(row, "bEquip", false),
        "wearItem" => |inv, row| inv.equipment(row, "bWear", true),
        "unwearItem" => |inv, row| inv.equipment(row, "bWear", false),
        "wearLoadout" => Inventory::wear_loadout,
        "enhanceItemLocal" | "enhanceItemShop" => Inventory::enhance,
        _ => return None,
    })
}

fn int(row: &Value, key: &str) -> Option<i64> {
    let value = row.get(key)?;
    match value {
        Value::String(s) => s.trim().parse().ok(),
        Value::Number(n) => n.as_i64().or_else(|| flex::int(value).ok()),
        _ => None,
    }
}

fn flag(row: &Value, key: &str) -> bool {
    match row.get(key) {
        Some(Value::String(text)) => text == "1" || text.eq_ignore_ascii_case("true"),
        Some(value) => flex::bool(value).unwrap_or(false),
        None => false,
    }
}

pub(super) fn failed(row: &Value) -> bool {
    ["success", "bSuccess", "bitSuccess"]
        .iter()
        .any(|&key| row.get(key).is_some() && !flag(row, key))
}

fn item_id(row: &Value) -> Option<ItemId> {
    int(row, "ItemID").filter(|id| *id > 0).map(ItemId)
}

fn char_id(row: &Value) -> Option<CharItemId> {
    int(row, "CharItemID").filter(|id| *id > 0).map(CharItemId)
}

fn each_item(rows: &Value, mut visit: impl FnMut(ItemId, &Value)) {
    match rows {
        Value::Object(map) => {
            for (key, row) in map {
                let id = item_id(row).or_else(|| key.trim().parse().ok().map(ItemId));
                if let Some(id) = id.filter(|id| id.0 > 0 && row.is_object()) {
                    visit(id, row);
                }
            }
        }
        Value::Array(rows) => {
            for row in rows {
                if let Some(id) = item_id(row) {
                    visit(id, row);
                }
            }
        }
        _ => {}
    }
}

fn add_slots(slots: &mut Option<i64>, row: &Value) {
    if flag(row, "bitSuccess")
        && let Some(added) = int(row, "iSlots").filter(|n| *n > 0)
    {
        *slots = slots.map(|n| n.saturating_add(added));
    }
}

impl Inventory {
    pub fn apply(&mut self, cmd: &str, body: &Value) -> bool {
        self.apply_at(cmd, body, Instant::now())
    }

    pub(super) fn apply_at(&mut self, cmd: &str, body: &Value, now: Instant) -> bool {
        if cmd == GetDropPacket::CMD {
            self.pick(body, now);
            return true;
        }
        let Some(update) = handler(cmd) else {
            return false;
        };
        update(self, body);
        true
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn bank_loaded(&self) -> bool {
        self.bank_loaded
    }

    pub fn get(&self, place: Place) -> Option<&Stacks> {
        let loaded = if place == Bank {
            self.bank_loaded
        } else {
            self.loaded
        };
        loaded.then_some(&self.stacks[place as usize])
    }

    pub fn slots(&self, place: Place) -> Option<i64> {
        match place {
            Bag => self.bag_slots,
            House => self.house_slots,
            Bank => self.bank_slots,
            _ => None,
        }
    }

    pub fn bank_count(&self) -> Option<i64> {
        self.bank_count
    }

    pub(super) fn held(&self, id: ItemId) -> Option<&Stack> {
        [Bag, House, Temp]
            .into_iter()
            .find_map(|place| self.get(place)?.by_id(id).next())
    }

    /// The game builds invTree in inventory order, replacing earlier rows with the same ID.
    pub fn tree_item(&self, id: ItemId) -> Option<&Stack> {
        [Bag, House, Temp]
            .into_iter()
            .find_map(|place| self.get(place)?.by_id(id).next_back())
    }

    pub fn held_quantity(&self, item: i64) -> i64 {
        self.held(ItemId(item)).map_or(-1, |stack| stack.qty)
    }

    fn user_data(&mut self, body: &Value) {
        let data = body.get("data").unwrap_or(body);
        self.bag_slots = int(data, "iBagSlots").or(self.bag_slots);
        self.house_slots = int(data, "iHouseSlots").or(self.house_slots);
        self.bank_slots = int(data, "iBankSlots").or(self.bank_slots);
        self.level = int(data, "intLevel").or(self.level);
        self.member = int(data, "iUpgDays").map(|days| days >= 0).or(self.member);
    }

    fn load(&mut self, body: &Value) {
        let Some(rows) = body["items"].as_array() else {
            crate::diagnostic::body("loadInventoryBig", "expected items array", body);
            return;
        };
        let mut errors = RowErrors::new("loadInventoryBig");
        self.stacks[Bag as usize] = Stacks::from_rows(&mut errors, rows);
        self.stacks[House as usize] = body["hitems"]
            .as_array()
            .map_or_else(Stacks::default, |rows| Stacks::from_rows(&mut errors, rows));
        if let Some(rows) = body["titems"].as_array() {
            self.stacks[Temp as usize] = Stacks::from_rows(&mut errors, rows);
        }
        self.bank_count = int(body, "bankCount").or(self.bank_count);
        self.user_data(body);
        self.loaded = true;
    }

    pub fn begin_bank_load(&mut self) -> BankSnapshot {
        // A character can be replaced while an earlier HTTP request is still in flight.
        static NEXT_LOAD: AtomicU64 = AtomicU64::new(1);
        self.snapshot = BankSnapshot(NEXT_LOAD.fetch_add(1, Ordering::Relaxed));
        self.bank_changes = Some(BankChanges::default());
        self.snapshot
    }

    pub fn cancel_bank_load(&mut self, snapshot: BankSnapshot) {
        if self.snapshot == snapshot {
            self.bank_changes = None;
        }
    }

    pub fn finish_bank_load(&mut self, snapshot: BankSnapshot, rows: &[Value]) {
        if self.snapshot == snapshot && self.bank_changes.is_some() {
            self.load_bank(rows);
        }
    }

    pub fn load_bank(&mut self, rows: &[Value]) {
        let mut bank = Stacks::from_rows(&mut RowErrors::new("char/bank"), rows);
        let changes = self.bank_changes.take().unwrap_or_default();
        for receipt in changes.pending {
            receipt.apply(&mut bank);
        }
        let changed = changes.touched;
        if !changed.is_empty() {
            let current = std::mem::take(&mut self.stacks[Bank as usize]);
            for &(id, character) in &changed {
                if current.position(id, character).is_none()
                    && let Some(pos) = bank.update_position(id, character)
                {
                    bank.take(pos);
                }
            }
            for item in current.rows.into_values() {
                if changed.contains(&(item.id, item.char_id)) {
                    if let Some(pos) = bank.update_position(item.id, item.char_id) {
                        bank.patch(pos, item.wire(), item.qty);
                    } else {
                        bank.push(item);
                    }
                }
            }
        }
        self.bank_count = Some(bank.iter().filter(|item| !item.flag("bCoins")).count() as i64);
        self.stacks[Bank as usize] = bank;
        self.unresolved_bank = HashMap::new();
        self.bank_loaded = true;
    }

    fn load_bank_packet(&mut self, body: &Value) {
        let Some(rows) = body["items"]
            .as_array()
            .filter(|_| flag(body, "bitSuccess"))
        else {
            return;
        };
        // The socket can load one category at a time. Only the HTTP snapshot replaces the bank.
        let bank = &mut self.stacks[Bank as usize];
        let mut errors = RowErrors::new("loadBank");
        for (index, row) in rows.iter().enumerate() {
            let Some(id) = item_id(row) else {
                errors.record(format_args!("invalid ItemID at items[{index}]"), row);
                continue;
            };
            let pos = if let Some(pos) = bank.update_position(id, char_id(row)) {
                let qty = int(row, "iQty").unwrap_or(bank.rows[&pos].qty);
                bank.patch(pos, row, qty);
                pos
            } else {
                bank.push(Stack::new(id, row.clone()))
            };
            if let Some(changed) = &mut self.bank_changes {
                changed.touched.insert((id, bank.rows[&pos].char_id));
            }
        }
        let used = bank.iter().filter(|item| !item.flag("bCoins")).count() as i64;
        self.bank_count = Some(used.max(self.bank_count.unwrap_or(0)));
    }

    fn bank_slot(&mut self, item: &Stack, delta: i64) {
        if let Some(changed) = &mut self.bank_changes {
            changed.touched.insert((item.id, item.char_id));
        }
        if !item.flag("bCoins") {
            self.bank_count = self
                .bank_count
                .map(|count| count.saturating_add(delta).max(0));
        }
    }

    fn find(
        &self,
        places: &[Place],
        id: ItemId,
        character: Option<CharItemId>,
    ) -> Option<(Place, usize)> {
        places.iter().find_map(|&place| {
            self.stacks[place as usize]
                .position(id, character)
                .map(|pos| (place, pos))
        })
    }

    fn take(&mut self, place: Place, pos: usize) -> Stack {
        let item = self.stacks[place as usize].take(pos);
        if place == Bank {
            self.bank_slot(&item, -1);
        } else if place == Bag && item.flag("bEquip") && item.usable() {
            self.set_consumable(Some(item.id));
        }
        item
    }

    fn push(&mut self, place: Place, item: Stack) -> usize {
        if place == Bank {
            self.bank_slot(&item, 1);
        }
        self.stacks[place as usize].push(item)
    }

    fn retire(&mut self, place: Place, pos: usize) {
        let mut item = self.take(place, pos);
        if self
            .find(&[Bag, Temp, House, Bank, Drops], item.id, None)
            .is_none()
        {
            if place == Temp {
                item.wire["bTemp"] = true.into();
            }
            self.templates.insert(item.id, item.wire);
        }
    }

    fn remember(&mut self, rows: &Value) {
        each_item(rows, |id, row| {
            if row["sName"].is_string()
                && !self.templates.contains_key(&id)
                && self
                    .find(&[Bag, Temp, House, Bank, Drops], id, None)
                    .is_none()
            {
                self.templates.insert(id, row.clone());
            }
        });
    }

    fn quest_items(&mut self, body: &Value) {
        let remember = |quest: &Value| {
            self.remember(&quest["oReqd"]);
            self.remember(&quest["oItems"]);
            for key in ["itemsS", "itemsC", "itemsR", "itemsrand"] {
                self.remember(&quest["oRewards"][key]);
            }
        };
        match &body["quests"] {
            Value::Array(quests) => quests.iter().for_each(remember),
            Value::Object(quests) => quests.values().for_each(remember),
            _ => {}
        }
    }

    fn template(&mut self, id: ItemId) -> Option<Stack> {
        let wire = self.templates.remove(&id).or_else(|| {
            let (place, pos) = self.find(&[Bag, Temp, House, Bank, Drops], id, None)?;
            Some(self.stacks[place as usize].rows[&pos].wire.clone())
        })?;
        Some(Stack::template(id, wire))
    }

    fn wheel(&mut self, body: &Value) {
        // Wheel tokens can arrive with only the object key identifying the item.
        for (id, character, quantity) in [
            (
                ItemId(18927),
                "charItem1",
                int(body, "dropQty").unwrap_or(1),
            ),
            (ItemId(19189), "charItem2", 1),
        ] {
            let mut token = body["dropItems"][id.0.to_string()].clone();
            if token.is_object() {
                token["ItemID"] = id.0.into();
                token["CharItemID"] = body[character].clone();
                token["iQty"] = quantity.into();
                if self.held(id).is_none() {
                    token["bBank"] = 0.into();
                }
                self.add(id, &token, None);
            }
        }
        if let Some(id) = item_id(&body["Item"]) {
            let mut prize = body["Item"].clone();
            prize["CharItemID"] = body["CharItemID"].clone();
            prize["iQty"] = 1.into();
            prize["bBank"] = 0.into();
            self.add(id, &prize, None);
        }
        self.add_items(body);
    }

    fn add_items(&mut self, body: &Value) {
        each_item(&body["items"], |id, row| self.add(id, row, None));
    }

    fn locate_update(&self, id: ItemId, row: &Value) -> Option<(Place, usize)> {
        let places: &[Place] = if flag(row, "bTemp") {
            &[Temp]
        } else if flag(row, "bBank") {
            &[Bank, Bag, House]
        } else if row.get("bBank").is_none() {
            &[Bag, House, Temp, Bank]
        } else {
            &[Bag, House, Temp]
        };
        self.find(places, id, char_id(row))
    }

    fn add(&mut self, id: ItemId, row: &Value, base: Option<Stack>) {
        let character = char_id(row);
        let prior = self.locate_update(id, row);
        let delta = int(row, "iQty")
            .or_else(|| base.as_ref().map(|item| item.qty))
            .unwrap_or(0);
        let base = base.or_else(|| {
            if prior.is_none()
                && (self.templates.contains_key(&id)
                    || row.get("sName").is_none()
                    || row.get("sType").is_none())
            {
                self.template(id)
            } else {
                None
            }
        });
        let known = prior
            .map(|(place, pos)| &self.stacks[place as usize].rows[&pos])
            .or(base.as_ref());
        let pool = if row["sType"].is_string() || flag(row, "bHouse") {
            Pool::of(row)
        } else {
            known.map_or(Pool::Bag, |item| item.pool)
        };
        let banked = match (row.get("bBank"), prior) {
            (Some(_), _) => flag(row, "bBank"),
            (None, Some((place, _))) => place == Bank,
            (None, None) => {
                character
                    .and_then(|key| self.unresolved_bank.get(&key))
                    .is_some_and(|known| known.is_none_or(|item| item == id))
                    || self.bank_changes.as_ref().is_some_and(|changes| {
                        changes
                            .pending
                            .iter()
                            .rev()
                            .any(|receipt| receipt.matches(id, character))
                    })
            }
        };
        let place = if flag(row, "bTemp")
            || row.get("bTemp").is_none()
                && (matches!(prior, Some((Temp, _)))
                    || character.is_none() && known.is_some_and(|item| item.flag("bTemp")))
        {
            Temp
        } else if pool != Pool::Class && banked {
            Bank
        } else if pool == Pool::House || matches!(prior, Some((House, _))) {
            House
        } else {
            Bag
        };
        if place == Bank
            && let Some((from @ (Bag | House), pos)) = prior
        {
            self.transfer(from, pos, Bank);
        }
        let stacks = &mut self.stacks[place as usize];
        let pos = stacks.update_position(id, character);
        let remaining = int(row, "iQtyNow");
        if place == Bank && !self.bank_loaded && pos.is_none() && remaining.is_none() {
            if let Some(key) = character {
                self.unresolved_bank.insert(key, Some(id));
            }
            if let Some(changes) = &mut self.bank_changes {
                let mut item =
                    base.unwrap_or_else(|| Stack::new(id, Value::Object(Default::default())));
                item.patch(row);
                changes.pending.push(BankReceipt {
                    id: Some(id),
                    character,
                    delta,
                    remaining,
                    award: Some(item),
                });
            }
            return;
        }
        if place == Bank
            && let Some(changed) = &mut self.bank_changes
        {
            changed.touched.insert((
                id,
                character.or_else(|| pos.and_then(|p| stacks.rows[&p].char_id)),
            ));
        }
        let old_qty = pos.map_or(0, |p| stacks.rows[&p].qty);
        let qty = remaining.unwrap_or_else(|| old_qty.saturating_add(delta));
        if qty <= 0 && pool != Pool::Class {
            if let Some(pos) = pos {
                self.retire(place, pos);
            }
        } else if let Some(pos) = pos {
            stacks.patch(pos, row, qty);
        } else {
            let mut item =
                base.unwrap_or_else(|| Stack::new(id, Value::Object(Default::default())));
            item.patch(row);
            item.set_qty(qty);
            if place == Bank && !self.bank_loaded {
                // A sparse receipt can update a stack already included in bankCount.
                stacks.push(item);
            } else {
                self.push(place, item);
            }
        }
    }

    fn turn_in(&mut self, body: &Value) {
        let Some(pairs) = body["sItems"].as_str() else {
            return;
        };
        for pair in pairs.split(',') {
            let Some((id, count)) = pair.split_once(':') else {
                continue;
            };
            let (Ok(id), Ok(count)) = (id.trim().parse(), count.trim().parse::<i64>()) else {
                continue;
            };
            if count > 0
                && let Some((place, pos)) = self.find(&[Bag, House, Temp], ItemId(id), None)
            {
                self.consume(place, pos, count, None);
            }
        }
    }

    pub(super) fn receipt_item(&self, body: &Value) -> Option<ItemId> {
        item_id(body).or_else(|| {
            let key = char_id(body)?;
            [Bag, House, Bank, Temp]
                .into_iter()
                .find_map(|place| self.stacks[place as usize].by_char_id(key))
                .map(|item| item.id)
                .or_else(|| self.unresolved_bank.get(&key).copied().flatten())
        })
    }

    fn remove(&mut self, body: &Value) {
        if failed(body) {
            return;
        }
        let character = char_id(body);
        let id = self.receipt_item(body);
        let banked = flag(body, "bBank");
        let remaining = int(body, "iQtyNow");
        let Some((mut place, mut pos)) = id.and_then(|id| self.locate_update(id, body)) else {
            if self.bank_loaded {
                return;
            }
            if let Some(key) = character {
                if remaining.is_some_and(|qty| qty <= 0) {
                    self.unresolved_bank.remove(&key);
                } else if banked {
                    self.unresolved_bank.insert(key, id);
                }
            }
            if (banked || (character.is_some() && body.get("bBank").is_none()))
                && (id.is_some() || character.is_some())
                && let Some(changes) = &mut self.bank_changes
            {
                changes.pending.push(BankReceipt {
                    id,
                    character,
                    delta: -int(body, "iQty").unwrap_or(1).max(0),
                    remaining,
                    award: None,
                });
            }
            return;
        };
        if banked
            && matches!(place, Bag | House)
            && self.stacks[place as usize].rows[&pos].pool != Pool::Class
        {
            pos = self.transfer(place, pos, Bank);
            place = Bank;
        }
        self.consume(place, pos, int(body, "iQty").unwrap_or(1), remaining);
    }

    fn consume(&mut self, place: Place, pos: usize, count: i64, now: Option<i64>) {
        let item = self.stacks[place as usize].rows.get_mut(&pos).unwrap();
        if place == Bank
            && let Some(changed) = &mut self.bank_changes
        {
            changed.touched.insert((item.id, item.char_id));
        }
        let left = now.unwrap_or_else(|| item.qty.saturating_sub(count.max(0)));
        if left <= 0 || item.pool == Pool::Class || item.slot() == EquipmentSlot::CLASS {
            self.retire(place, pos);
        } else {
            item.set_qty(left);
        }
    }

    fn class_points(&mut self, body: &Value, increment: bool) {
        let Some(points) = int(body, "iCP") else {
            return;
        };
        let name = body["sClassName"].as_str().filter(|name| !name.is_empty());
        if let Some(class) = self.stacks[Bag as usize].class_mut(name) {
            class.set_qty(if increment {
                class.qty.saturating_add(points)
            } else {
                points
            });
        }
    }

    fn transfer(&mut self, from: Place, pos: usize, to: Place) -> usize {
        let mut item = self.take(from, pos);
        item.wire["bBank"] = i64::from(to == Bank).into();
        let to = if to == Bag && item.pool == Pool::House {
            House
        } else {
            to
        };
        // An HTTP snapshot can already include this exact transfer.
        if let Some(character) = item.char_id
            && let Some(pos) = self.stacks[to as usize].position(item.id, Some(character))
        {
            return pos;
        }
        self.push(to, item)
    }

    fn deposit(&mut self, body: &Value) {
        if flag(body, "bSuccess")
            && let Some(id) = item_id(body)
            && let Some((from, pos)) = self.find(&[Bag, House], id, char_id(body))
        {
            self.transfer(from, pos, Bank);
        }
    }

    fn withdraw(&mut self, body: &Value) {
        if !failed(body)
            && let Some(id) = item_id(body)
            && let Some((_, pos)) = self.find(&[Bank], id, char_id(body))
        {
            self.transfer(Bank, pos, Bag);
        }
    }

    fn swap(&mut self, body: &Value) {
        if failed(body) {
            return;
        }
        let (Some(carried), Some(banked)) = (int(body, "invItemID"), int(body, "bankItemID"))
        else {
            return;
        };
        let inventory = self.find(
            &[Bag, House],
            ItemId(carried),
            int(body, "invCharItemID").map(CharItemId),
        );
        let bank = self.find(
            &[Bank],
            ItemId(banked),
            int(body, "bankCharItemID").map(CharItemId),
        );
        if let (Some((from, outgoing)), Some((_, incoming))) = (inventory, bank) {
            self.transfer(from, outgoing, Bank);
            self.transfer(Bank, incoming, Bag);
        }
    }

    fn offer(&mut self, body: &Value) {
        if !body["Wheel"].is_null() {
            return;
        }
        each_item(&body["items"], |id, row| {
            if flag(row, "bTemp") {
                return;
            }
            let qty = int(row, "iQty").unwrap_or(1).max(1);
            let drops = &mut self.stacks[Drops as usize];
            if let Some(pos) = drops.position(id, None) {
                drops.patch(pos, row, drops.rows[&pos].qty.saturating_add(qty));
            } else {
                let mut item = self
                    .template(id)
                    .unwrap_or_else(|| Stack::new(id, row.clone()));
                item.patch(row);
                item.set_qty(qty);
                self.push(Drops, item);
            }
        });
    }

    /// Returns true when the caller should wait for a getDrop reply, including
    /// when another caller already requested this item.
    pub fn accept_drop<E>(
        &mut self,
        id: ItemId,
        now: Instant,
        send: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let Some(offer) = self.get(Drops).and_then(|drops| drops.by_id(id).next()) else {
            return Ok(false);
        };
        let previous = self.pickups.get(&id);
        if previous.is_some_and(|p| p.pending(now)) {
            return Ok(true);
        }
        if self.has_space_for(offer.wire(), None, None) == Some(false) {
            return Ok(false);
        }
        // Keep timed-out requests for late replies, but never evict a live pickup.
        let mut evict = None;
        if self.pickups.len() == MAX_PICKUPS && previous.is_none() {
            let oldest = self
                .pickups
                .iter()
                .filter(|(_, pickup)| !pickup.pending(now))
                .min_by_key(|(_, pickup)| pickup.sent);
            let Some((&old, _)) = oldest else {
                return Ok(false);
            };
            evict = Some(old);
        }
        let quantity = offer.qty;
        send()?;
        if let Some(old) = evict {
            self.pickups.remove(&old);
        }
        let pickup = self.pickups.entry(id).or_insert_with(|| Pickup {
            sent: now,
            attempts: Vec::new(),
            receipt: Receipt::default(),
            quantity: None,
        });
        pickup.expire(now);
        // Callers who joined an earlier attempt can still be waiting for this offer.
        if pickup.receipt.result().is_some() {
            pickup.receipt = Receipt::default();
        }
        pickup.sent = now;
        pickup.attempts.push(now);
        pickup.quantity = Some(quantity);
        Ok(true)
    }

    pub fn pickup_receipt(&self, id: ItemId) -> Option<Receipt> {
        self.pickups.get(&id).map(|p| p.receipt.clone())
    }

    fn pick(&mut self, body: &Value, now: Instant) {
        let Some(id) = item_id(body) else { return };
        let success = flag(body, "bSuccess");
        let mut requested = None;
        if let Some(pickup) = self.pickups.get_mut(&id) {
            pickup.expire(now);
            if success {
                requested = pickup.quantity.take();
            }
            // Keep the oldest deadline. Repeated successes must not extend a lost request.
            pickup.attempts.pop();
            if success || pickup.attempts.is_empty() {
                let _ = pickup.receipt.0.set(success);
            }
            if pickup.attempts.is_empty() {
                self.pickups.remove(&id);
            }
        }
        if !success {
            return;
        }
        // The loader closes all offers for this ItemID. Later drops can have
        // enlarged the stack since the request, so use its sent quantity as fallback.
        let mut offer = self.stacks[Drops as usize]
            .position(id, None)
            .map(|pos| self.take(Drops, pos));
        if let Some(quantity) = requested {
            offer = offer.or_else(|| self.template(id));
            if let Some(item) = &mut offer {
                item.set_qty(quantity);
            }
        }
        self.add(id, body, offer);
    }

    pub fn reject_drop(&mut self, id: ItemId, now: Instant) -> bool {
        if self.pickups.get(&id).is_some_and(|p| p.pending(now)) {
            return false;
        }
        let Some(pos) = self.stacks[Drops as usize].position(id, None) else {
            return false;
        };
        self.retire(Drops, pos);
        true
    }

    pub fn can_wear(&self, item: &Stack) -> bool {
        !item.flag("bUpg") || self.member != Some(false)
    }

    pub fn can_equip(&self, item: &Stack) -> bool {
        self.can_wear(item)
            && self
                .level
                .is_none_or(|level| item.number("EnhLvl").unwrap_or_default() <= level)
    }

    fn equipment(&mut self, body: &Value, field: &str, on: bool) {
        if failed(body) {
            return;
        }
        let Some(id) = item_id(body) else { return };
        let Some((place, pos)) = self.find(&[Bag, Temp, House], id, char_id(body)) else {
            return;
        };
        let target = &self.stacks[place as usize].rows[&pos];
        let slot = target.slot().0.to_owned();
        let consumable = target.usable();
        if on {
            let matches = |item: &Stack| {
                if consumable {
                    item.usable()
                } else {
                    !slot.is_empty() && item.slot().0 == slot
                }
            };
            for bag in [Bag, Temp, House] {
                let stacks = &mut self.stacks[bag as usize];
                if field == "bEquip" {
                    stacks.unequip_where(matches);
                } else {
                    for item in stacks.rows.values_mut() {
                        if matches(item) && item.flag(field) {
                            item.wire[field] = 0.into();
                        }
                    }
                }
            }
        }
        let stacks = &mut self.stacks[place as usize];
        if field == "bEquip" {
            stacks.set_equipped(pos, on);
        } else {
            stacks.rows.get_mut(&pos).unwrap().wire[field] = i64::from(on).into();
        }
    }

    pub fn consumable_equipped(&self) -> bool {
        self.stacks[Bag as usize].equipped().any(Stack::usable)
    }

    pub fn set_consumable(&mut self, id: Option<ItemId>) {
        let bag = &mut self.stacks[Bag as usize];
        let consumable =
            |item: &Stack| item.usable() && !item.text("sLink").eq_ignore_ascii_case("none");
        let target = id
            .and_then(|id| bag.position(id, None))
            .filter(|pos| consumable(&bag.rows[pos]));
        if id.is_some() && target.is_none() {
            return;
        }
        bag.unequip_where(consumable);
        if let Some(pos) = target {
            bag.set_equipped(pos, true);
        }
    }

    fn wear_loadout(&mut self, body: &Value) {
        if !body["costume"].is_object() || failed(body) {
            return;
        }
        for item in self.stacks[Bag as usize].rows.values_mut() {
            let slot = item.slot();
            if slot.is_costume() {
                let worn = item_id(&body["costume"][slot.0]) == Some(item.id);
                if item.flag("bWear") != worn {
                    item.wire["bWear"] = i64::from(worn).into();
                }
            }
        }
    }

    fn enhance(&mut self, body: &Value) {
        if failed(body) {
            return;
        }
        let bag = &mut self.stacks[Bag as usize];
        for id in body["ItemIDs"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(body.get("ItemID"))
        {
            let Ok(id) = flex::int(id) else { continue };
            bag.enhance(ItemId(id), body);
        }
    }

    pub(super) fn remove_temp(&mut self, id: ItemId, quantity: i64) {
        if quantity > 0
            && let Some(pos) = self.stacks[Temp as usize].position(id, None)
        {
            self.consume(Temp, pos, quantity, None);
        }
    }

    pub(super) fn buy(&mut self, body: &Value, order: Option<OrderedItem>) {
        if !flag(body, "bitSuccess") || flag(body, "virtual") {
            return;
        }
        let Some(id) = order
            .as_ref()
            .map(|item| item.id)
            .or_else(|| self.receipt_item(body))
        else {
            return;
        };
        let listing = order.and_then(|item| item.listing);
        self.add(id, body, listing.map(|row| Stack::new(id, row)));
    }
}
