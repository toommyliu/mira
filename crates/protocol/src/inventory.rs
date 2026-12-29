use serde_json::Value;

use crate::{
    DamageTarget, Enhancement, EnhancementKind, FactionRequirement, GearBoost, GearEffect, Item,
    ItemCount, ItemPool, Shop, ShopItem, Slot, TempItem, World, flex, rank,
    world::{Field, rows},
};

#[derive(Debug, Default)]
pub struct Inventory {
    pub items: Vec<Item>,
    pub house: Vec<Item>,
    pub bank: Vec<Item>,
    pub temp: Vec<TempItem>,
    pub drops: Vec<Item>,
    pub capacity: i32,
    pub bank_capacity: i32,
    pub house_capacity: i32,
    pub bank_loaded: bool,
    pub bank_count: i32,
    bank_epoch: u64,
    // A repeat pickup can consist of just the quantity, even just after a turn-in.
    last_turn_in: Vec<Item>,
    pub purchase: Option<(ShopItem, i32, bool)>,
}

impl ItemPool {
    pub fn of(category: &str, meta: &str, house: bool) -> Self {
        match category {
            "Class" => ItemPool::Class,
            "House" | "Wall Item" | "Floor Item" | "Guild" => ItemPool::House,
            _ if house => ItemPool::House,
            "Item" if meta.trim().parse::<u32>().is_ok() => ItemPool::Bag,
            "Item" | "Note" | "Quest Item" | "Resource" => ItemPool::Misc,
            _ => ItemPool::Bag,
        }
    }
}
fn gear_boost(entry: &str) -> Option<GearBoost> {
    let (key, value) = entry.split_once(':')?;
    let multiplier = value.trim().parse::<f64>().ok()?;
    if !multiplier.is_finite() || multiplier <= 1. {
        return None;
    }
    let effect = match key.trim().to_lowercase().as_str() {
        "cp" => GearEffect::ClassPoints,
        "gold" => GearEffect::Gold,
        "rep" => GearEffect::Rep,
        "exp" => GearEffect::Xp,
        "dmgall" => GearEffect::Damage {
            against: DamageTarget::All,
        },
        key => GearEffect::Damage {
            against: DamageTarget::named(key)?,
        },
    };
    Some(GearBoost {
        effect,
        percent: ((multiplier - 1.) * 100.).round() as i32,
    })
}

fn enhancement(v: &Value) -> Option<Enhancement> {
    Some(Enhancement {
        id: v["EnhID"].int().filter(|n| *n > 0)?,
        level: v["EnhLvl"].n(),
        pattern_id: v["EnhPatternID"]
            .int()
            .or_else(|| v["EnhPID"].int())
            .or_else(|| v["PatternID"].int()),
        proc_id: v["ProcID"].int(),
        dps: v["EnhDPS"].int(),
        range: v["EnhRng"].int(),
        rarity: v["EnhRty"].int(),
    })
}

fn char_id(v: &Value) -> Option<i64> {
    let id = &v["CharItemID"];
    id.as_i64()
        .or_else(|| id.text().parse().ok())
        .or_else(|| flex::whole(id.number()?))
}

impl Item {
    fn read((key, v): (Option<i32>, &Value)) -> Option<Self> {
        let item_id = v["ItemID"].int().or(key).filter(|id| *id > 0)?;
        let category = v["sType"].text();
        let meta = v["sMeta"].text();
        let points = (category == "Class").then(|| v["iQty"].n());
        let mut item = Self {
            item_id,
            char_item_id: char_id(v),
            name: v["sName"].text().into(),
            description: v["sDesc"].text().into(),
            quantity: if points.is_some() {
                1
            } else {
                v["iQty"].int().unwrap_or(1)
            },
            max_stack: v["iStk"].n().max(1),
            category: category.into(),
            slot: v["sES"].text().into(),
            link: v["sLink"].text().into(),
            meta: meta.into(),
            boosts: meta.split(',').filter_map(gear_boost).collect(),
            file: v["sFile"].text().into(),
            equipped: v["bEquip"].flag(),
            member: v["bUpg"].flag(),
            coins: v["bCoins"].flag(),
            pool: ItemPool::of(category, meta, v["bHouse"].flag()),
            class_rank: points.map(rank),
            class_points: points,
            enhancement: enhancement(v),
            ..Self::default()
        };
        item.wearable = item.slot().is_costume();
        item.worn = item.wearable && v["bWear"].flag();
        Some(item)
    }
}

fn take(items: &mut Vec<Item>, id: i32) -> Option<Item> {
    let index = items.iter().position(|item| item.item_id == id)?;
    Some(items.remove(index))
}

fn put(items: &mut Vec<Item>, mut item: Item, total: Option<i32>) {
    if let Some(i) = items.iter().position(|i| i.item_id == item.item_id) {
        let old = &mut items[i];
        old.quantity = total.unwrap_or_else(|| old.quantity.saturating_add(item.quantity));
        old.char_item_id = item.char_item_id.or(old.char_item_id);
        if old.quantity <= 0 {
            items.remove(i);
        }
    } else {
        item.quantity = total.unwrap_or(item.quantity);
        if item.quantity > 0 {
            items.push(item);
        }
    }
}

impl Inventory {
    pub(crate) fn load(&mut self, row: &Value) {
        self.purchase = None;
        self.items = rows(&row["items"]).filter_map(Item::read).collect();
        self.house = rows(&row["hitems"]).filter_map(Item::read).collect();
        self.bank_count = row["bankCount"].n();
    }

    pub(crate) fn has_class(&self, id: i32, points: i32) -> bool {
        self.items
            .iter()
            .any(|item| item.item_id == id && item.class_points.is_some_and(|cp| cp >= points))
    }

    pub fn quantity(&self, id: i32) -> i32 {
        self.items
            .iter()
            .find(|i| i.item_id == id)
            .map(|i| i.quantity)
            .or_else(|| {
                self.temp
                    .iter()
                    .find(|i| i.item_id == id)
                    .map(|i| i.quantity)
            })
            .unwrap_or(0)
    }

    pub fn used(&self, pool: ItemPool) -> i32 {
        self.items.iter().filter(|item| item.pool == pool).count() as i32
    }

    pub fn free_slots(&self, pool: ItemPool) -> i32 {
        match pool {
            ItemPool::Class => i32::MAX,
            ItemPool::House => self.house_capacity.saturating_sub(self.house.len() as i32),
            _ => self.capacity.saturating_sub(self.used(pool)),
        }
        .max(0)
    }

    pub fn has_space(&self, id: i32, pool: ItemPool, quantity: i32, outgoing: Option<i32>) -> bool {
        if quantity <= 0 {
            return false;
        }
        let items = if pool == ItemPool::House {
            &self.house
        } else {
            &self.items
        };
        if let Some(held) = items.iter().find(|i| i.item_id == id) {
            return held.max_stack.saturating_sub(held.quantity) >= quantity;
        }
        self.free_slots(pool) > 0
            || outgoing.is_some_and(|id| items.iter().any(|i| i.item_id == id && i.pool == pool))
    }

    pub fn begin_bank_load(&mut self) -> u64 {
        self.bank_epoch += 1;
        self.bank_epoch
    }

    pub fn replace_bank(&mut self, epoch: u64, bytes: &[u8]) -> Result<bool, crate::wire::Error> {
        if self.bank_epoch != epoch {
            return Ok(false);
        }
        let data: Value = serde_json::from_slice(bytes).map_err(|_| crate::wire::Error::Json)?;
        let list = data.get("items").unwrap_or(&data);
        if !list.is_array() {
            return Err(crate::wire::Error::Json);
        }
        self.bank = rows(list).filter_map(Item::read).collect();
        self.bank_loaded = true;
        self.bank_count = self.bank.iter().filter(|i| !i.coins).count() as i32;
        self.bank_epoch += 1;
        Ok(true)
    }

    fn deposit(&mut self, item: Item, total: Option<i32>) {
        let before = self.bank.len() as i32;
        let counted = !item.coins && (self.bank_loaded || total.is_none());
        put(&mut self.bank, item, total);
        if counted {
            self.bank_count = (self.bank_count + (self.bank.len() as i32 - before)).max(0);
        }
    }

    fn store(&mut self, item: Item, total: Option<i32>) {
        let items = if item.pool == ItemPool::House {
            &mut self.house
        } else {
            &mut self.items
        };
        put(items, item, total);
    }

    fn credit(&mut self, item: Item, row: &Value) {
        let total = row["iQtyNow"].int();
        if row["bBank"].flag() && item.pool != ItemPool::Class {
            self.bank_epoch += 1;
            self.deposit(item, total);
        } else {
            self.store(item, total);
        }
    }

    fn add(&mut self, item: Item, v: &Value, owned: bool) {
        let id = item.item_id;
        let temp = v["bTemp"].flag()
            || (item.char_item_id.is_none()
                && !v["bBank"].flag()
                && (self.temp.iter().any(|i| i.item_id == id)
                    || (v.get("bTemp").is_none() && !owned)));
        if !temp {
            self.credit(item, v);
            return;
        }
        if let Some(i) = self.temp.iter().position(|i| i.item_id == id) {
            let held = &mut self.temp[i];
            held.quantity = held.quantity.saturating_add(item.quantity);
            if held.quantity <= 0 {
                self.temp.remove(i);
            }
        } else if item.quantity > 0 {
            self.temp.push(TempItem {
                item_id: id,
                name: item.name,
                quantity: item.quantity,
                max_stack: item.max_stack,
            });
        }
    }

    fn consume(&mut self, id: i32, qty: i32) {
        if let Some(i) = self.temp.iter().position(|t| t.item_id == id) {
            self.temp[i].quantity = self.temp[i].quantity.saturating_sub(qty);
            if self.temp[i].quantity <= 0 {
                self.temp.remove(i);
            }
        } else if let Some(i) = self.items.iter().position(|t| t.item_id == id) {
            self.items[i].quantity = self.items[i].quantity.saturating_sub(qty);
            if self.items[i].quantity <= 0 {
                let mut item = self.items.remove(i);
                item.char_item_id = None;
                self.last_turn_in.push(item);
            }
        }
    }

    fn remove(&mut self, v: &Value) {
        let id = char_id(v);
        let in_bank = v["bBank"].flag();
        let matches = |item: &Item| {
            if let Some(id) = id.filter(|id| *id > 0) {
                item.char_item_id == Some(id)
            } else {
                Some(item.item_id) == v["ItemID"].int()
            }
        };
        let lists = if in_bank {
            self.bank_epoch += 1;
            [Some(&mut self.bank), None]
        } else {
            [Some(&mut self.items), Some(&mut self.house)]
        };
        for items in lists.into_iter().flatten() {
            let Some(i) = items.iter().position(matches) else {
                continue;
            };
            let item = &mut items[i];
            item.quantity = v["iQtyNow"]
                .int()
                .unwrap_or_else(|| item.quantity.saturating_sub(v["iQty"].n().max(1)));
            if item.quantity <= 0 || item.pool == ItemPool::Class {
                if in_bank && !item.coins {
                    self.bank_count = (self.bank_count - 1).max(0);
                }
                items.remove(i);
            }
            break;
        }
    }

    fn bank_move(&mut self, cmd: &str, v: &Value) {
        self.bank_epoch += 1;
        let id = v["ItemID"].n();
        let (to_bank, to_bag) = match cmd {
            "bankFromInv" => (id, 0),
            "bankToInv" => (0, id),
            _ => (v["invItemID"].n(), v["bankItemID"].n()),
        };
        let deposit = take(&mut self.items, to_bank).or_else(|| take(&mut self.house, to_bank));
        if let Some(item) = take(&mut self.bank, to_bag) {
            if !item.coins {
                self.bank_count = (self.bank_count - 1).max(0);
            }
            self.store(item, None);
        }
        if let Some(item) = deposit {
            self.deposit(item, None);
        }
    }

    fn equip(&mut self, id: i32, wear: bool, on: bool) {
        let Some(item) = self.items.iter().find(|i| i.item_id == id) else {
            return;
        };
        let slot = item.slot.clone();
        for item in &mut self.items {
            if item.item_id != id && (!on || item.slot != slot) {
                continue;
            }
            let active = item.item_id == id && on;
            if wear {
                item.worn = active && item.slot().is_costume();
            } else {
                item.equipped = active;
            }
        }
    }

    pub(crate) fn packet(&mut self, cmd: &str, row: &Value, me: i32) {
        if !row.success() {
            return;
        }
        match cmd {
            "addItems" | "dropItem" => {
                for (key, v) in rows(&row["items"]) {
                    let Some(mut item) = Item::read((key, v)) else {
                        continue;
                    };
                    let known = self
                        .items
                        .iter()
                        .chain(&self.house)
                        .chain(&self.last_turn_in)
                        .find(|i| i.item_id == item.item_id);
                    if item.name.is_empty()
                        && let Some(old) = known
                    {
                        item = Item {
                            quantity: item.quantity,
                            char_item_id: item.char_item_id.or(old.char_item_id),
                            ..old.clone()
                        };
                    }
                    if cmd == "dropItem" {
                        put(&mut self.drops, item, None);
                    } else {
                        self.add(item, v, known.is_some());
                    }
                }
            }
            "getDrop" => {
                let id = row["ItemID"].n();
                if let Some(mut item) =
                    take(&mut self.drops, id).or_else(|| Item::read((None, row)))
                {
                    item.char_item_id = char_id(row).or(item.char_item_id);
                    item.quantity = row["iQty"].int().unwrap_or(item.quantity);
                    item.enhancement = enhancement(row).or(item.enhancement);
                    self.credit(item, row);
                }
            }
            "turnIn" => {
                self.last_turn_in.clear();
                for pair in row["sItems"].text().split(',') {
                    if let Some((a, b)) = pair.split_once(':')
                        && let (Ok(id), Ok(qty)) = (a.parse(), b.parse())
                        && qty > 0
                    {
                        self.consume(id, qty);
                    }
                }
            }
            "removeItem" => self.remove(row),
            "loadBank" => {
                self.bank_epoch += 1;
                for item in rows(&row["items"]).filter_map(Item::read) {
                    take(&mut self.bank, item.item_id);
                    self.bank.push(item);
                }
                self.bank_loaded = true;
            }
            "bankFromInv" | "bankToInv" | "bankSwapInv" => self.bank_move(cmd, row),
            "equipItem" | "unequipItem" | "wearItem" | "unwearItem"
                if row["uid"].int().unwrap_or(me) == me =>
            {
                self.equip(
                    row["ItemID"].n(),
                    cmd.contains("wear"),
                    !cmd.starts_with("un"),
                )
            }
            _ => {}
        }
    }
}

impl ShopItem {
    fn read((key, v): (Option<i32>, &Value)) -> Option<Self> {
        let item = Item::read((None, v))?;
        let mut requirements: Vec<_> = rows(&v["turnin"])
            .filter_map(|(id, input)| ItemCount::read(id, input))
            .collect();
        let token = v["TokID"].n();
        let qty = v["TokQty"].n();
        if token > 0 && qty > 0 {
            if let Some(cost) = requirements.iter_mut().find(|c| c.item_id == token) {
                cost.quantity = cost.quantity.saturating_add(qty);
            } else {
                requirements.push(ItemCount {
                    item_id: token,
                    name: v["TokName"].text().into(),
                    quantity: qty,
                });
            }
        }
        let faction = v["FactionID"]
            .int()
            .filter(|id| *id > 1)
            .map(|id| FactionRequirement {
                id,
                name: v["sFaction"].text().into(),
                rep: v["iReqRep"].n(),
            });
        let enhancement = if item.category.eq_ignore_ascii_case("enhancement") {
            Slot::of(&item.slot).map(|slot| {
                (
                    slot,
                    EnhancementKind {
                        pattern_id: v["PatternID"].n(),
                        proc_id: v["ItemProcID"].n(),
                    },
                )
            })
        } else {
            None
        };
        Some(Self {
            shop_item_id: v["ShopItemID"].int().or(key)?,
            class: v["iClass"]
                .int()
                .filter(|id| *id > 0)
                .map(|id| (id, v["iReqCP"].n())),
            item_id: item.item_id,
            name: item.name,
            description: item.description,
            category: item.category,
            quantity: item.quantity.max(1),
            max_stack: item.max_stack,
            slot: item.slot,
            meta: item.meta,
            link: item.link,
            file: item.file,
            coins: item.coins,
            member: item.member,
            cost: v["iCost"].n().max(0),
            level: v["iLvl"].n(),
            faction,
            requirements,
            enhancement,
            enhancement_id: v["EnhID"].int().filter(|n| *n > 0),
            remaining: v["iQtyRemain"].int().filter(|n| *n >= 0),
            progress: v["iQSindex"]
                .int()
                .filter(|slot| *slot >= 0)
                .zip(v["iQSvalue"].int()),
        })
    }

    pub fn units(&self, requested: i32) -> Option<i32> {
        let bundle = self.quantity.max(1);
        if requested < 1 {
            return None;
        }
        requested
            .checked_add(bundle - 1)?
            .checked_div(bundle)?
            .checked_mul(bundle)
    }

    fn purchased(self, quantity: i32, v: &Value, house: bool) -> Item {
        let pool = ItemPool::of(&self.category, &self.meta, house);
        let mut item = Item {
            item_id: self.item_id,
            char_item_id: char_id(v),
            name: self.name,
            description: self.description,
            category: self.category,
            quantity,
            max_stack: self.max_stack,
            slot: self.slot,
            link: self.link,
            boosts: self.meta.split(',').filter_map(gear_boost).collect(),
            meta: self.meta,
            file: self.file,
            coins: self.coins,
            member: self.member,
            pool,
            class_points: (pool == ItemPool::Class).then_some(0),
            class_rank: (pool == ItemPool::Class).then_some(1),
            enhancement: enhancement(v).or_else(|| {
                self.enhancement_id.map(|id| Enhancement {
                    id,
                    ..Default::default()
                })
            }),
            ..Default::default()
        };
        item.wearable = item.slot().is_costume();
        item
    }
}

impl ItemCount {
    pub(crate) fn read(key: Option<i32>, row: &Value) -> Option<Self> {
        Some(Self {
            item_id: row["ItemID"].int().or(key).filter(|id| *id > 0)?,
            name: row["sName"].text().into(),
            quantity: row["iQty"].n().max(1),
        })
    }
}

impl World {
    fn affordable(&self, listing: &ShopItem) -> i32 {
        if (listing.member && !self.member)
            || listing
                .class
                .is_some_and(|(id, cp)| !self.inventory.has_class(id, cp))
            || self
                .shop
                .as_ref()
                .and_then(|s| s.achievement.as_ref())
                .is_some_and(|(name, index)| !self.progress.achievement(name, *index))
            || listing
                .faction
                .as_ref()
                .is_some_and(|req| self.reputation(req.id) < req.rep)
            || listing
                .progress
                .is_some_and(|(slot, value)| self.progress.value(slot).unwrap_or_default() < value)
        {
            return 0;
        }
        let funds = if listing.coins { self.coins } else { self.gold };
        let mut most = funds
            .checked_div(listing.cost)
            .unwrap_or(100_000)
            .min(100_000);
        for cost in &listing.requirements {
            most = most.min(
                (self.inventory.quantity(cost.item_id) / cost.quantity.max(1))
                    .saturating_mul(listing.quantity),
            );
        }
        most
    }

    pub fn max_buy(&self, listing: &ShopItem) -> i32 {
        let inv = &self.inventory;
        let held = inv
            .items
            .iter()
            .chain(&inv.house)
            .chain(&inv.bank)
            .find(|i| i.item_id == listing.item_id);
        let bundle = listing.quantity.max(1);
        let space = listing
            .max_stack
            .max(bundle)
            .saturating_sub(held.map_or(0, |i| i.quantity));
        let limit = self
            .affordable(listing)
            .min(space)
            .min(listing.remaining.unwrap_or(i32::MAX))
            .max(0);
        limit / bundle * bundle
    }

    pub fn can_buy(&self, listing: &ShopItem, requested: i32) -> bool {
        let Some(units) = listing.units(requested) else {
            return false;
        };
        units <= self.max_buy(listing) && self.fits_purchase(listing, units)
    }

    pub fn fits_purchase(&self, listing: &ShopItem, units: i32) -> bool {
        let inv = &self.inventory;
        let bundle = listing.quantity.max(1);
        let limit = listing.max_stack.max(bundle);
        if units <= 0 || units > limit {
            return false;
        }
        if let Some(held) = inv
            .items
            .iter()
            .chain(&inv.house)
            .chain(&inv.bank)
            .find(|i| i.item_id == listing.item_id)
        {
            return limit.saturating_sub(held.quantity) >= units;
        }
        let pool = ItemPool::of(
            &listing.category,
            &listing.meta,
            self.shop.as_ref().is_some_and(|s| s.house),
        );
        inv.free_slots(pool) > 0
            || listing.requirements.iter().any(|r| {
                inv.items.iter().any(|i| {
                    i.item_id == r.item_id
                        && i.pool == pool
                        && i.quantity <= r.quantity.saturating_mul(units / bundle)
                })
            })
    }

    pub fn can_enhance(&self, listing: &ShopItem) -> bool {
        listing.enhancement.is_some()
            && listing.level <= self.me.level as i32
            && self.affordable(listing) > 0
    }

    pub fn reputation(&self, id: i32) -> i32 {
        self.factions
            .iter()
            .find(|f| f.faction_id == id)
            .map_or(0, |f| f.rep)
    }

    fn spend(&mut self, coins: bool, amount: i32) {
        let balance = if coins {
            &mut self.coins
        } else {
            &mut self.gold
        };
        *balance = balance.saturating_sub(amount).max(0);
    }

    pub(crate) fn shop_packet(&mut self, cmd: &str, row: &Value) {
        match cmd {
            "loadShop" => {
                let shop = &row["shopinfo"];
                let Some(id) = shop["ShopID"].int() else {
                    return;
                };
                let items: Vec<_> = rows(&shop["items"]).filter_map(ShopItem::read).collect();
                self.shop = Some(Shop {
                    id,
                    name: shop["sName"].text().into(),
                    achievement: shop["sField"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .zip(shop["iIndex"].int()),
                    merge: items.iter().any(|i| !i.requirements.is_empty()),
                    limited: shop["bLimited"].flag(),
                    house: shop["bHouse"].flag(),
                    items,
                });
            }
            "loadHairShop" => {
                self.hair_shop = row["HairShopID"].int().or_else(|| row["ShopID"].int())
            }
            "buyItem" => {
                let Some((listing, _, _)) = &self.inventory.purchase else {
                    return;
                };
                if row["ItemID"].int().is_some_and(|id| id != listing.item_id) {
                    return;
                }
                let Some((listing, units, house)) = self.inventory.purchase.take() else {
                    return;
                };
                if !row.success() {
                    return;
                }
                let qty = row["iQty"].int().unwrap_or(units).max(1);
                self.spend(listing.coins, listing.cost.saturating_mul(qty));
                self.inventory
                    .credit(listing.purchased(qty, row, house), row);
            }
            "sellItem" if row.success() => {
                self.inventory.remove(row);
                self.spend(row["bCoins"].flag(), row["intAmount"].n().saturating_neg());
            }
            "enhanceItemShop" if row.success() => {
                let Some(enhancement) = enhancement(row) else {
                    return;
                };
                for id in row["ItemIDs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Field::int)
                {
                    if let Some(item) = self.inventory.items.iter_mut().find(|i| i.item_id == id) {
                        item.enhancement = Some(enhancement.clone());
                    }
                }
                self.spend(row["bCoins"].flag(), row["iCost"].n());
            }
            _ => {}
        }
    }
}
