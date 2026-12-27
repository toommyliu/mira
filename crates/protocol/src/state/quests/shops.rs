use std::{collections::VecDeque, time::Instant};

use serde::Serialize;
use serde_json::Value;

use crate::{
    EquipmentSlot, FactionId, ItemId, ShopId, ShopItemId,
    diagnostic::RowErrors,
    flex,
    model::{inventory::ItemCount, shops::FactionRequirement},
    packet::inventory::REPLY_TIMEOUT,
    state::{
        OrderedItem,
        inventory::{Inventory, Materials, Place},
        world::{Character, World},
    },
};

use super::{Quests, definition::requirements, flag, int, owned_quantity};

#[derive(Debug, Serialize)]
pub struct OpenShop {
    pub id: ShopId,
    pub name: String,
    pub merge: bool,
    pub limited: bool,
    pub house: bool,
    pub items: Vec<Listing>,
    #[serde(skip)]
    open: bool,
    #[serde(skip)]
    achievement: Option<(String, i64)>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub shop_item_id: ShopItemId,
    pub item_id: ItemId,
    pub name: String,
    description: String,
    category: String,
    slot: String,
    pattern_id: Option<i64>,
    proc_id: Option<i64>,
    quantity: i64,
    max_stack: i64,
    cost: Option<i64>,
    coins: Option<bool>,
    member: Option<bool>,
    level: i64,
    faction: Option<FactionRequirement>,
    requirements: Vec<ItemCount>,
    #[serde(skip)]
    gates: Gates,
    #[serde(skip)]
    pub wire: Value,
}

#[derive(Debug)]
struct Gates {
    staff: Option<bool>,
    remaining: Option<i64>,
    quest: Option<(i64, i64)>,
    class: Option<(ItemId, i64)>,
    materials: Materials,
    merge: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurchaseError {
    Ineligible,
    Unsupported,
}

#[derive(Debug)]
pub struct Purchase {
    pub shop: ShopId,
    pub listing: ShopItemId,
    pub item: ItemId,
    pub quantity: u32,
}

// The receipt can omit the item and arrive after the shop has been replaced.
#[derive(Debug)]
struct Order {
    shop: ShopId,
    listing: ShopItemId,
    item: OrderedItem,
    price: Option<(i64, bool)>,
}

#[derive(Debug, Default)]
pub(super) struct Orders {
    pending: VecDeque<(Instant, Order)>,
    unmatched: usize,
    last_send: Option<Instant>,
}

impl Orders {
    fn send(&mut self, now: Instant, order: impl FnOnce() -> Order) {
        // Expire on send so a lone late receipt can still settle. Once the caller
        // has timed out, its missing reply must not consume a new purchase.
        let expired = |sent| now.saturating_duration_since(sent) >= REPLY_TIMEOUT;
        if self.last_send.replace(now).is_some_and(expired) {
            self.unmatched = 0;
        }
        while self.pending.front().is_some_and(|&(sent, _)| expired(sent)) {
            self.pending.pop_front();
        }

        // Raw sends can bypass the purchase cooldown. If replies stop, bound retained
        // listings and wait for the backlog to drain before matching sparse receipts.
        const MAX_PENDING: usize = 64;
        if self.unmatched > 0 || self.pending.len() == MAX_PENDING {
            self.unmatched = self.unmatched.saturating_add(self.pending.len() + 1);
            self.pending.clear();
            return;
        }
        self.pending.push_back((now, order()));
    }

    fn receive(&mut self, body: &Value, item: Option<ItemId>) -> Option<Order> {
        if self.unmatched > 0 {
            self.unmatched -= 1;
            return None;
        }
        let listing = int(&body["ShopItemID"])
            .filter(|&id| id > 0)
            .map(ShopItemId);
        let shop = int(&body["ShopID"]).filter(|&id| id > 0).map(ShopId);
        let index = self.pending.iter().position(|(_, order)| {
            item.is_none_or(|id| id == order.item.id)
                && listing.is_none_or(|id| id == order.listing)
                && shop.is_none_or(|id| id == order.shop)
        })?;
        self.pending.remove(index).map(|(_, order)| order)
    }
}

impl Listing {
    fn parse(row: &Value) -> Option<Self> {
        let text = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
        let restriction = |key: &str| row.get(key).map_or(Some(false), |v| flex::bool(v).ok());
        let faction = match int(&row["FactionID"]).filter(|&id| id > 1) {
            Some(id) => Some(FactionRequirement {
                id: id.try_into().ok()?,
                name: text("sFaction"),
                rep: int(&row["iReqRep"]).unwrap_or(0).try_into().ok()?,
            }),
            None => None,
        };
        let class = int(&row["iClass"])
            .filter(|&id| id > 0)
            .map(|id| (ItemId(id), int(&row["iReqCP"]).unwrap_or(0)));
        let quest = int(&row["iQSindex"])
            .filter(|&slot| slot >= 0)
            .map(|slot| (slot, int(&row["iQSvalue"]).unwrap_or(0)));
        Some(Self {
            shop_item_id: ShopItemId(int(&row["ShopItemID"]).filter(|&id| id > 0)?),
            item_id: ItemId(int(&row["ItemID"]).filter(|&id| id > 0)?),
            name: text("sName"),
            description: text("sDesc"),
            category: text("sType"),
            slot: text("sES"),
            pattern_id: int(&row["PatternID"]),
            proc_id: int(&row["ItemProcID"]),
            quantity: int(&row["iQty"]).unwrap_or(1),
            max_stack: int(&row["iStk"]).unwrap_or(1),
            cost: int(&row["iCost"]).filter(|&cost| cost >= 0),
            coins: row.get("bCoins").and_then(|value| flex::bool(value).ok()),
            member: restriction("bUpg"),
            level: int(&row["iLvl"]).unwrap_or(0),
            faction,
            requirements: requirements(&row["turnin"], &Value::Null)?,
            wire: row.clone(),
            gates: Gates {
                staff: restriction("bStaff"),
                remaining: int(&row["iQtyRemain"]),
                quest,
                class,
                materials: Materials::parse(row),
                merge: !row["turnin"].is_null(),
            },
        })
    }

    pub fn max_buy_quantity(&self, inventory: &Inventory, character: &Character) -> Option<i64> {
        if !inventory.loaded() {
            return None;
        }
        let owned = |id| owned_quantity(inventory, id).unwrap_or(0);
        let room = if EquipmentSlot(&self.slot) == EquipmentSlot::CLASS {
            1
        } else {
            self.max_stack.saturating_sub(owned(self.item_id)).max(0)
        };
        if room == 0 {
            return Some(0);
        }
        let mut most = room;
        let cost = self.cost?;
        if cost > 0 {
            let funds = if self.coins? {
                character.coins?
            } else {
                character.gold?
            };
            most = most.min(funds / cost);
        }
        let sets = self.gates.materials.max_sets(inventory, owned);
        if self.gates.merge {
            most = most.min(sets.unwrap_or(most)).saturating_mul(self.quantity);
        } else if let Some(sets) = sets {
            most = most.min(sets.saturating_mul(self.quantity));
        }
        Some(most.min(room).clamp(0, 100_000))
    }
}

impl Quests {
    pub(super) fn load_shop(&mut self, body: &Value) {
        let info = &body["shopinfo"];
        let Some(id) = int(&info["ShopID"]).filter(|&id| id > 0).map(ShopId) else {
            return;
        };
        let Some(rows) = info["items"].as_array() else {
            return;
        };
        let mut errors = RowErrors::new("loadShop");
        let items: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                let item = Listing::parse(row);
                if item.is_none() {
                    errors.record(format_args!("invalid listing in shop {id}"), row);
                }
                item
            })
            .collect();
        if let Some(shop) = self.shop.as_mut().filter(|s| s.id == id && s.limited) {
            let size = shop.items.len();
            shop.items.extend(items);
            shop.items.drain(..shop.items.len() - size);
            shop.merge = shop
                .items
                .iter()
                .any(|item| item.wire.get("turnin").is_some());
            shop.open = true;
            return;
        }
        self.shop = Some(OpenShop {
            id,
            name: info["sName"].as_str().unwrap_or_default().to_owned(),
            merge: rows.iter().any(|item| item.get("turnin").is_some()),
            limited: flag(&info["bLimited"]),
            house: flag(&info["bHouse"]),
            items,
            open: true,
            achievement: info["sField"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|field| (field.to_owned(), int(&info["iIndex"]).unwrap_or(0))),
        });
    }

    pub fn shop(&self) -> Option<&OpenShop> {
        self.shop.as_ref()
    }

    pub(in crate::state) fn start_purchase(
        &mut self,
        item: ItemId,
        shop_id: ShopId,
        listing: ShopItemId,
        now: Instant,
    ) {
        let row = self
            .shop
            .as_ref()
            .filter(|shop| shop.id == shop_id)
            .and_then(|shop| {
                shop.items
                    .iter()
                    .find(|row| row.item_id == item && row.shop_item_id == listing)
            });
        // Raw packet sends may refer to a listing we never saw. They still occupy
        // a place in the response stream.
        self.orders.send(now, || Order {
            shop: shop_id,
            listing,
            item: OrderedItem {
                id: item,
                listing: row.map(|row| row.wire.clone()),
            },
            price: row.and_then(|row| row.cost.zip(row.coins)),
        });
    }

    pub fn shop_open(&self, id: Option<ShopId>) -> bool {
        self.shop()
            .is_some_and(|s| s.open && id.is_none_or(|id| id == s.id))
    }

    pub fn close_shop(&mut self, id: Option<ShopId>) -> bool {
        let Some(shop) = self
            .shop
            .as_mut()
            .filter(|s| s.open && id.is_none_or(|id| id == s.id))
        else {
            return false;
        };
        shop.open = false;
        true
    }

    pub fn purchase(
        &self,
        item: &Listing,
        quantity: u32,
        inventory: &Inventory,
        world: &World,
    ) -> Result<Purchase, PurchaseError> {
        use PurchaseError::*;
        let shop = self.shop().filter(|s| s.open).ok_or(Ineligible)?;
        let character = &world.character;
        let gates = &item.gates;
        let count = i64::from(quantity);
        if quantity == 0 {
            return Err(Ineligible);
        }
        if !character.initialized
            || !inventory.loaded()
            || item.quantity < 1
            || matches!(item.item_id.0, 319 | 2083 | 407..=410)
        {
            return Err(Unsupported);
        }
        if shop.limited && gates.remaining.ok_or(Unsupported)? < count
            || item.member.ok_or(Unsupported)? && !character.member.ok_or(Unsupported)?
            || gates.staff.ok_or(Unsupported)?
                && self.progress.access_level.ok_or(Unsupported)? < 40
            || shop.achievement.as_ref().is_some_and(|(field, index)| {
                self.progress.achievement(field, *index) != Some(true)
            })
            || gates
                .quest
                .is_some_and(|(slot, value)| self.progress.value(slot).unwrap_or(-1) < value)
            || gates
                .class
                .is_some_and(|(id, points)| owned_quantity(inventory, id).unwrap_or(-1) < points)
            || item.faction.as_ref().is_some_and(|f| {
                self.progress.reputation(FactionId(i64::from(f.id))) < i64::from(f.rep)
            })
        {
            return Err(Ineligible);
        }
        let cost = item.cost.ok_or(Unsupported)?;
        let coins = if cost == 0 {
            item.coins.unwrap_or(false)
        } else {
            item.coins.ok_or(Unsupported)?
        };
        if cost > 0 {
            let balance = if coins {
                character.coins
            } else {
                character.gold
            }
            .ok_or(Unsupported)?;
            if balance / cost < count {
                return Err(Ineligible);
            }
        }
        if [Place::Bag, Place::House, Place::Bank]
            .into_iter()
            .any(|place| {
                inventory.get(place).is_some_and(|stacks| {
                    stacks
                        .by_id(item.item_id)
                        .any(|stack| stack.number("iStk").is_some_and(|max| stack.qty >= max))
                })
            })
            || item
                .max_buy_quantity(inventory, character)
                .ok_or(Unsupported)?
                < count
            || !inventory
                .has_space_with_costs(&item.wire, Some((count, &item.gates.materials)), None)
                .ok_or(Unsupported)?
        {
            return Err(Ineligible);
        }
        Ok(Purchase {
            shop: shop.id,
            listing: item.shop_item_id,
            item: item.item_id,
            quantity,
        })
    }

    pub(in crate::state) fn settle_purchase(
        &mut self,
        body: &Value,
        item: Option<ItemId>,
        character: &mut Character,
    ) -> Option<OrderedItem> {
        let bought = self.orders.receive(body, item)?;
        let success = flag(&body["bitSuccess"]);
        let quantity = int(&body["iQty"]).filter(|&qty| qty > 0);
        if let Some(shop) = self
            .shop
            .as_mut()
            .filter(|s| s.id == bought.shop && s.limited)
            && let Some(listing) = shop
                .items
                .iter_mut()
                .find(|row| row.shop_item_id == bought.listing && row.item_id == bought.item.id)
        {
            if flag(&body["bSoldOut"]) {
                listing.gates.remaining = Some(0);
            } else if success {
                listing.gates.remaining = listing
                    .gates
                    .remaining
                    .zip(quantity)
                    .map(|(stock, bought)| stock.saturating_sub(bought).max(0));
            }
        }
        if success && let Some((cost @ 1.., coins)) = bought.price {
            let funds = if coins {
                &mut character.coins
            } else {
                &mut character.gold
            };
            *funds = funds
                .zip(quantity)
                .map(|(money, qty)| money.saturating_sub(cost.saturating_mul(qty)).max(0));
        }
        Some(bought.item)
    }
}
