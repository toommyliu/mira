use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::{Checked, Events, Fields, Listing, World, WorldEvent, rows};
use crate::{CharItemId, EntityId, FactionId, ItemId, encode, flex};

const KEPT_AT_ZERO: ItemId = ItemId(45739);
const COSTUME: [&str; 4] = ["Weapon", "he", "ba", "co"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvCat {
    Class,
    House,
    Misc,
    Bag,
}

impl InvCat {
    pub const MISC_TYPES: [&str; 4] = ["Item", "Note", "Quest Item", "Resource"];

    fn class_or_house(kind: &str, house: bool) -> Option<Self> {
        match kind {
            "Class" => Some(Self::Class),
            "House" | "Wall Item" | "Floor Item" | "Guild" => Some(Self::House),
            _ if house => Some(Self::House),
            _ => None,
        }
    }

    pub fn classify(kind: &str, meta: &str, house: bool) -> Self {
        if let Some(pool) = Self::class_or_house(kind, house) {
            return pool;
        }
        let meta = meta.trim();
        match kind {
            "Item" if !meta.is_empty() && meta.bytes().all(|b| b.is_ascii_digit()) => Self::Bag,
            _ if Self::MISC_TYPES.contains(&kind) => Self::Misc,
            _ => Self::Bag,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::House => "house",
            Self::Misc => "misc",
            Self::Bag => "bag",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enhancement {
    pub id: i64,
    pub pattern: u32,
    pub level: u32,
    pub rarity: u32,
    pub dps: i32,
    pub range: i32,
    pub proc_id: Option<u32>,
}

impl Enhancement {
    pub(super) fn read(row: &Value) -> Checked<Option<Self>> {
        let Some(id) = row.num("EnhID")?.filter(|&n| n > 0) else {
            return Ok(None);
        };
        Ok(Some(Self {
            id,
            pattern: row.num("EnhPID")?.or(row.num("EnhPatternID")?).unwrap_or(0),
            level: row.num("EnhLvl")?.unwrap_or(0),
            rarity: row.num("EnhRty")?.unwrap_or(0),
            dps: row.num("EnhDPS")?.unwrap_or(0),
            range: row.num("EnhRng")?.unwrap_or(0),
            proc_id: row.num("ProcID")?.or(row.num("ItemProcID")?),
        }))
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: ItemId,
    pub char_item_id: Option<CharItemId>,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub slot: String,
    pub meta: String,
    pub link: String,
    pub file: String,
    pub icon: String,
    pub qty: u32,
    pub max_stack: u32,
    pub level: u32,
    pub rarity: i32,
    pub cost: u64,
    pub coins: bool,
    pub temp: bool,
    pub house: bool,
    pub member: bool,
    pub equipped: bool,
    pub wearable: bool,
    pub worn: bool,
    pub purchase_hours: Option<f64>,
    pub purchased_at_ms: Option<i64>,
    pub quest_slot: i32,
    pub quest_value: i32,
    pub enhancement: Option<Enhancement>,
}

impl Item {
    pub(super) fn id(row: &Value, key: Option<i64>) -> Checked<ItemId> {
        row.num("ItemID")?
            .or(key)
            .filter(|&id| id > 0)
            .map(ItemId)
            .ok_or("ItemID")
    }

    pub(super) fn read(row: &Value, key: Option<i64>) -> Checked<Self> {
        Ok(Self {
            id: Self::id(row, key)?,
            char_item_id: row.num("CharItemID")?.map(CharItemId),
            name: row.text("sName").into(),
            description: row.text("sDesc").into(),
            kind: row.text("sType").into(),
            slot: row.text("sES").into(),
            meta: Self::read_meta(&row["sMeta"]).into_owned(),
            link: row.text("sLink").into(),
            file: row.text("sFile").into(),
            icon: row.text("sIcon").into(),
            qty: row.num("iQty")?.unwrap_or(1),
            max_stack: row.num("iStk")?.unwrap_or(1),
            level: row.num("iLvl")?.unwrap_or(0),
            rarity: row.num("iRty")?.unwrap_or(0),
            cost: row.num("iCost")?.unwrap_or(0),
            coins: row.flag("bCoins")?.unwrap_or(false),
            temp: row.flag("bTemp")?.unwrap_or(false),
            house: row.flag("bHouse")?.unwrap_or(false),
            member: row.flag("bUpg")?.unwrap_or(false),
            equipped: row.flag("bEquip")?.unwrap_or(false),
            wearable: row.get("bWear").is_some(),
            worn: row.flag("bWear")?.unwrap_or(false),
            purchase_hours: flex::opt_float(&row["iHrs"]).map_err(|_| "iHrs")?,
            purchased_at_ms: row.num("tPurchase")?,
            quest_slot: row.num("iQSIndex")?.or(row.num("iQSindex")?).unwrap_or(-1),
            quest_value: row.num("iQSValue")?.or(row.num("iQSvalue")?).unwrap_or(0),
            enhancement: Enhancement::read(row)?,
        })
    }

    pub fn read_meta(value: &Value) -> Cow<'_, str> {
        match value {
            Value::Number(n) => Cow::Owned(n.to_string()),
            _ => Cow::Borrowed(value.as_str().unwrap_or_default()),
        }
    }

    pub fn pool(&self) -> InvCat {
        InvCat::classify(&self.kind, &self.meta, self.house)
    }

    pub fn in_house(&self) -> bool {
        InvCat::class_or_house(&self.kind, self.house) == Some(InvCat::House)
    }

    pub fn bank_item(&self) -> encode::BankItem {
        encode::BankItem {
            item: self.id,
            stack: self.char_item_id.unwrap_or(CharItemId(0)),
            ac: self.coins,
            equipped: self.equipped,
            is_class: self.pool() == InvCat::Class,
        }
    }
}

#[derive(Debug)]
pub struct Faction {
    pub id: FactionId,
    pub name: String,
    pub rep: u32,
}

#[derive(Default)]
pub(crate) struct BankSnapshot {
    pub items: Vec<Item>,
    pub malformed: Vec<&'static str>,
}

impl<'de> Deserialize<'de> for BankSnapshot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct BankRows;

        impl<'de> Visitor<'de> for BankRows {
            type Value = BankSnapshot;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an array of bank items")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<BankSnapshot, A::Error> {
                let mut bank = BankSnapshot::default();
                while let Some(row) = rows.next_element::<Value>()? {
                    match Item::read(&row, None) {
                        Ok(item) => bank.items.push(item),
                        Err(field) => bank.malformed.push(field),
                    }
                }
                Ok(bank)
            }
        }

        d.deserialize_seq(BankRows)
    }
}

#[derive(Debug, Default)]
pub struct Inventory {
    pub items: Vec<Item>,
    pub temp: Vec<Item>,
    pub drops: Vec<Item>,
    pub bank: Vec<Item>,
    pub bank_count: u32,
    pub bag_slots: u32,
    pub house_slots: u32,
    pub bank_slots: u32,
    pub loaded: bool,
    pub bank_loaded: bool,
    pub factions: Vec<Faction>,
    pub procs: BTreeMap<u32, String>,
    pub(super) epoch: u64,
    pending_bank: Option<u64>,
}

fn take(items: &mut Vec<Item>, id: ItemId) -> Option<Item> {
    let index = items.iter().position(|i| i.id == id)?;
    Some(items.remove(index))
}

fn deduct(items: &mut Vec<Item>, index: usize, qty: u32, now: Option<u32>) {
    let item = &mut items[index];
    item.qty = now.unwrap_or_else(|| item.qty.saturating_sub(qty));
    if item.pool() == InvCat::Class || (item.qty == 0 && item.id != KEPT_AT_ZERO) {
        items.remove(index);
    }
}

impl Inventory {
    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn bank_space(&self) -> encode::BankSpace {
        encode::BankSpace {
            count: self.bank_count,
            slots: self.bank_slots,
        }
    }

    pub fn has_space(&self, item: &Item, outgoing: Option<ItemId>) -> bool {
        self.has_space_in(item.pool(), Some(item.id), outgoing)
    }

    pub fn has_space_in(
        &self,
        pool: InvCat,
        incoming: Option<ItemId>,
        outgoing: Option<ItemId>,
    ) -> bool {
        self.space_after(pool, incoming, |i| Some(i.id) == outgoing)
    }

    pub fn has_space_for_purchase(&self, listing: &Listing, qty: u32) -> bool {
        let needs = listing.requirements(qty);
        self.space_after(listing.item.pool(), Some(listing.item.id), |i| {
            needs.get(&i.id).is_some_and(|&n| n >= i.qty)
        })
    }

    fn space_after(
        &self,
        pool: InvCat,
        incoming: Option<ItemId>,
        frees: impl Fn(&Item) -> bool,
    ) -> bool {
        let owned = incoming.and_then(|id| self.item(id));
        if pool == InvCat::Class
            || owned.is_some_and(|i| i.qty < i.max_stack || pool == InvCat::Misc)
        {
            return true;
        }
        let capacity = if pool == InvCat::House {
            self.house_slots
        } else {
            self.bag_slots
        };
        let used = self
            .items
            .iter()
            .filter(|i| i.pool() == pool && (i.id == KEPT_AT_ZERO || !frees(i)))
            .count();
        used < capacity as usize
    }

    fn load(&mut self, data: &Value, out: &mut Events) {
        match data.num("bankCount") {
            Ok(Some(count)) => self.bank_count = count,
            Err(field) => out.push(WorldEvent::Malformed(field)),
            Ok(None) => {}
        }
        let carried = data["items"].is_array() || data["items"].is_object();
        let house =
            data["hitems"].is_null() || data["hitems"].is_array() || data["hitems"].is_object();
        self.items
            .retain(|item| if item.in_house() { !house } else { !carried });
        if data["items"].is_null() {
            out.push(WorldEvent::Malformed("items"));
        }
        for key in ["items", "hitems"] {
            rows(data, key, out, |id, row, _| {
                let mut item = Item::read(row, id)?;
                item.house |= key == "hitems";
                self.items.push(item);
                Ok(())
            });
        }
        self.factions.clear();
        rows(data, "factions", out, |_, row, _| {
            self.factions.push(Faction {
                id: FactionId(row.required("FactionID")?),
                name: row.text("sName").into(),
                rep: row.num("iRep")?.unwrap_or(0),
            });
            Ok(())
        });
        self.procs.clear();
        rows(data, "procs", out, |key, row, _| {
            let id = row
                .num("ProcID")?
                .or(key)
                .and_then(|n| n.try_into().ok())
                .ok_or("ProcID")?;
            self.procs.insert(id, row.text("nam").into());
            Ok(())
        });
        self.loaded = carried && house;
    }

    pub fn bank_epoch(&self) -> u64 {
        self.epoch
    }

    pub fn begin_bank_load(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending_bank = Some(self.epoch);
    }

    pub fn replace_bank(&mut self, epoch: u64, mut items: Vec<Item>) -> bool {
        if epoch != self.epoch {
            return false;
        }
        items.retain(|i| i.pool() != InvCat::Class);
        items.sort_by_key(|i| i.id);
        items.dedup_by_key(|i| i.id);
        self.bank = items;
        self.bank_loaded = true;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }

    fn load_bank(&mut self, data: &Value, out: &mut Events) -> Checked {
        let epoch = self.pending_bank.take().unwrap_or(self.epoch);
        if epoch != self.epoch || data.flag("bitSuccess")? != Some(true) {
            return Ok(());
        }
        if !data["items"].is_array() && !data["items"].is_object() {
            return Err("items");
        }
        let mut items = Vec::new();
        rows(data, "items", out, |id, row, _| {
            items.push(Item::read(row, id)?);
            Ok(())
        });
        self.replace_bank(epoch, items);
        Ok(())
    }

    fn bank_changed(&mut self, added: bool, coins: bool) {
        self.epoch = self.epoch.wrapping_add(1);
        if !coins {
            self.bank_count = if added {
                self.bank_count.saturating_add(1)
            } else {
                self.bank_count.saturating_sub(1)
            };
        }
    }

    fn deposit(&mut self, id: ItemId) {
        if self.item(id).is_some_and(|i| i.pool() != InvCat::Class)
            && let Some(item) = take(&mut self.items, id)
        {
            self.bank_changed(true, item.coins);
            self.bank.push(item);
        }
    }

    fn withdraw(&mut self, id: ItemId) {
        if let Some(item) = take(&mut self.bank, id) {
            self.bank_changed(false, item.coins);
            self.items.push(item);
        }
    }

    pub fn reject_drop(&mut self, item: ItemId) -> bool {
        take(&mut self.drops, item).is_some()
    }

    fn offer(&mut self, item: Item) {
        if let Some(held) = self.drops.iter_mut().find(|i| i.id == item.id) {
            held.qty = held.qty.saturating_add(item.qty);
        } else {
            self.drops.push(item);
        }
    }

    pub(super) fn grant(&mut self, id: ItemId, row: &Value, source: Option<Item>) -> Checked {
        let known = source.as_ref().or_else(|| self.item(id)).or_else(|| {
            self.temp
                .iter()
                .chain(&self.bank)
                .chain(&self.drops)
                .find(|i| i.id == id)
        });
        let class =
            row.text("sType") == "Class" || known.is_some_and(|i| i.pool() == InvCat::Class);
        let bank = row.flag("bBank")? == Some(true) && !class;
        if bank && !self.bank_loaded {
            self.epoch = self.epoch.wrapping_add(1);
            return Ok(());
        }
        let qty = row.num("iQty")?.unwrap_or(1u32);
        let char_id = row.num("CharItemID")?.map(CharItemId);
        let enhancement = Enhancement::read(row)?;
        let temp = !bank
            && !class
            && row
                .flag("bTemp")?
                .unwrap_or_else(|| known.is_none_or(|i| i.temp));
        let now = if temp { None } else { row.num("iQtyNow")? };
        if bank {
            self.deposit(id);
        }
        let items = if bank {
            &mut self.bank
        } else if temp {
            &mut self.temp
        } else {
            &mut self.items
        };
        if let Some(item) = items.iter_mut().find(|i| i.id == id) {
            if let Some(source) = source {
                item.purchase_hours = source.purchase_hours.or(item.purchase_hours);
                item.purchased_at_ms = source.purchased_at_ms.or(item.purchased_at_ms);
            }
            item.qty = now.unwrap_or_else(|| item.qty.saturating_add(qty));
            item.char_item_id = char_id.or(item.char_item_id);
            item.enhancement = enhancement.or(item.enhancement);
            if bank {
                self.epoch = self.epoch.wrapping_add(1);
            }
        } else {
            let mut item = match source {
                Some(item) => item,
                None => Item::read(row, Some(id.0))?,
            };
            item.qty = now.unwrap_or(qty);
            item.temp = temp;
            item.char_item_id = char_id.or(item.char_item_id);
            item.enhancement = enhancement.or(item.enhancement);
            let coins = item.coins;
            items.push(item);
            if bank {
                self.bank_changed(true, coins);
            }
        }
        Ok(())
    }

    fn turn_in(&mut self, data: &Value, out: &mut Events) -> Checked {
        let temp = data.flag("bTemp")?;
        for pair in data["sItems"]
            .as_str()
            .ok_or("sItems")?
            .split(',')
            .filter(|s| !s.is_empty())
        {
            let Some((id, qty)) = pair
                .split_once(':')
                .and_then(|(a, b)| Some((ItemId(a.parse().ok()?), b.parse().ok()?)))
            else {
                out.push(WorldEvent::Malformed("sItems"));
                continue;
            };
            let items = if temp.unwrap_or_else(|| self.item(id).is_none()) {
                &mut self.temp
            } else {
                &mut self.items
            };
            if let Some(index) = items.iter().position(|i| i.id == id) {
                deduct(items, index, qty, None);
            }
        }
        Ok(())
    }

    fn remove(&mut self, row: &Value, sale: bool) -> Checked<bool> {
        let char_id = row.num("CharItemID")?.filter(|&id| id > 0).map(CharItemId);
        let bank = !sale && row.flag("bBank")? == Some(true);
        let id = if bank {
            row.num("ItemID")?.filter(|&n| n > 0).map(ItemId)
        } else {
            None
        };
        if id.is_none() && char_id.is_none() {
            return Err("CharItemID");
        }
        let qty = row.num("iQty")?.unwrap_or(1);
        let now = row.num("iQtyNow")?;
        if let Some(id) = id {
            self.deposit(id);
        }
        let items = if bank {
            &mut self.bank
        } else {
            &mut self.items
        };
        let Some(index) = items.iter().position(|i| match id {
            Some(id) => i.id == id,
            None => i.char_item_id == char_id,
        }) else {
            return Ok(false);
        };
        let coins = items[index].coins;
        let len = items.len();
        deduct(items, index, qty, now);
        if bank {
            if items.len() < len {
                self.bank_changed(false, coins);
            } else {
                self.epoch = self.epoch.wrapping_add(1);
            }
        }
        Ok(true)
    }

    fn dress(&mut self, cmd: &str, data: &Value) -> Checked {
        if cmd == "wearLoadout" {
            for item in &mut self.items {
                if COSTUME.contains(&item.slot.as_str()) {
                    item.worn = data["costume"][&item.slot].num("ItemID")? == Some(item.id.0);
                }
            }
            return Ok(());
        }
        let id = data.num("ItemID")?.map(ItemId);
        if cmd == "unwearItem" {
            for item in &mut self.items {
                if COSTUME.contains(&item.slot.as_str())
                    && (item.slot == data.text("sES")
                        || item.slot == data.text("strES")
                        || Some(item.id) == id)
                {
                    item.worn = false;
                }
            }
            return Ok(());
        }
        let id = id.ok_or("ItemID")?;
        let Some(selected) = self.item(id) else {
            return Ok(());
        };
        let slot = data["strES"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&selected.slot)
            .to_owned();
        let consumable = selected.kind == "Item";
        for item in &mut self.items {
            let same_slot = if consumable {
                item.kind == "Item"
            } else {
                !slot.is_empty() && item.slot == slot
            };
            match cmd {
                "wearItem"
                    if COSTUME.contains(&slot.as_str()) && (item.slot == slot || item.id == id) =>
                {
                    item.worn = item.id == id
                }
                "unequipItem" if item.id == id => item.equipped = false,
                "equipItem" if same_slot || item.id == id => item.equipped = item.id == id,
                _ => {}
            }
        }
        Ok(())
    }
}

impl World {
    pub(super) fn inventory_update(
        &mut self,
        cmd: &str,
        data: &Value,
        out: &mut Events,
    ) -> Checked {
        let inv = &mut self.inventory;
        match cmd {
            "loadInventoryBig" => inv.load(data, out),
            "loadBank" => inv.load_bank(data, out)?,
            "bankFromInv" if data.flag("bSuccess")? == Some(true) => {
                inv.deposit(ItemId(data.required("ItemID")?))
            }
            "bankToInv" => inv.withdraw(ItemId(data.required("ItemID")?)),
            "bankSwapInv" => {
                let from = ItemId(data.required("invItemID")?);
                let to = ItemId(data.required("bankItemID")?);
                if inv.item(from).is_some_and(|i| i.pool() != InvCat::Class)
                    && inv.bank.iter().any(|i| i.id == to)
                {
                    inv.deposit(from);
                    inv.withdraw(to);
                }
            }
            "dropItem" | "addItems" => rows(data, "items", out, |key, row, out| {
                let id = Item::id(row, key)?;
                if cmd == "dropItem" {
                    inv.offer(Item::read(row, key)?);
                    out.push(WorldEvent::DropOffered(id));
                } else {
                    inv.grant(id, row, None)?;
                }
                Ok(())
            }),
            "getDrop" if data.flag("bSuccess")? == Some(true) => {
                let id = ItemId(data.required("ItemID")?);
                let offer = take(&mut inv.drops, id);
                inv.grant(id, data, offer)?;
            }
            "turnIn" => inv.turn_in(data, out)?,
            "removeItem" => {
                inv.remove(data, false)?;
            }
            "sellItem" => {
                let amount = data.required("intAmount")?;
                let purse = if data.flag("bCoins")?.unwrap_or(false) {
                    &mut self.coins
                } else {
                    &mut self.gold
                };
                if inv.remove(data, true)? {
                    *purse = purse.saturating_add(amount);
                }
            }
            "equipItem" | "unequipItem" | "wearItem" | "unwearItem" | "wearLoadout" => {
                let uid = data.num("uid")?.map(EntityId);
                if uid.is_some() && uid == self.uid
                    || uid.is_none() && matches!(cmd, "wearLoadout" | "unwearItem" | "wearItem")
                {
                    inv.dress(cmd, data)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
