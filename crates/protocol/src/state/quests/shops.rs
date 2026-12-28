use std::{
    collections::VecDeque,
    sync::{Arc, OnceLock, Weak},
    time::{Duration, Instant},
};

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
    pub achievement: Option<(String, i64)>,
    #[serde(skip)]
    pub required_item: Option<ItemId>,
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
#[derive(Clone, Debug)]
struct Order {
    sent: Instant,
    expires: Instant,
    position: Position,
    shop: ShopId,
    listing: ShopItemId,
    item: OrderedItem,
    requested: Option<i64>,
    price: Option<(i64, bool)>,
    receipt: Option<Weak<OnceLock<bool>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Position {
    Ordered,
    Ambiguous,
    // A possible match for an outstanding reply, not another reply due.
    Alternative,
}

impl Order {
    fn same_listing(&self, other: &Self) -> bool {
        self.shop == other.shop
            && self.listing == other.listing
            && self.item.id == other.item.id
            && self.price == other.price
    }

    fn limit_wait(&mut self, deadline: Instant) {
        self.expires = self.expires.min(deadline.max(self.sent + REPLY_TIMEOUT));
    }

    fn mark_ambiguous(&mut self) {
        if self.position == Position::Ordered {
            self.position = Position::Ambiguous;
        }
    }
}

#[derive(Debug, Default)]
pub struct PurchaseReceipt(Arc<OnceLock<bool>>);

impl PurchaseReceipt {
    pub fn result(&self) -> Option<bool> {
        self.0.get().copied()
    }
}

// Keep enough information about evicted raw sends to distinguish a different item.
#[derive(Debug)]
struct Overflow {
    sent: Instant,
    common_item: Option<ItemId>,
}

#[derive(Debug, Default)]
pub(super) struct Orders {
    pending: VecDeque<Order>,
    // An ambiguous reply reduces the number due but leaves every candidate intact.
    outstanding: usize,
    overflow: Option<Overflow>,
}

impl Orders {
    // An unanswered request can still arrive after the script stops waiting.
    const RETENTION: Duration = Duration::from_secs(60);

    fn send(&mut self, order: Order) {
        const MAX_PENDING: usize = 64;
        let expired = self
            .overflow
            .as_ref()
            .is_some_and(|old| order.sent.saturating_duration_since(old.sent) >= Self::RETENTION);
        if expired {
            self.overflow = None;
        }
        let before = self.pending.len();
        self.pending.retain(|old| old.expires > order.sent);
        if self.overflow.is_none() && (expired || before != self.pending.len()) {
            self.outstanding = self.outstanding.min(self.pending.len());
            self.reconcile();
        }
        if self.pending.len() == MAX_PENDING
            && let Some(old) = self.pending.pop_front()
        {
            let overflow = self.overflow.get_or_insert(Overflow {
                sent: old.sent,
                common_item: Some(old.item.id),
            });
            overflow.sent = old.sent;
            overflow.common_item = overflow.common_item.filter(|&id| id == old.item.id);
        }
        self.pending.push_back(order);
        self.outstanding = self.outstanding.saturating_add(1);
    }

    fn receive(&mut self, body: &Value, item: Option<ItemId>) -> Option<Order> {
        if self
            .overflow
            .as_ref()
            .is_some_and(|old| old.common_item.zip(item).is_none_or(|(old, id)| old == id))
        {
            // The reply could also belong to a retained order. Expiring the
            // overflow alone cannot restore FIFO for those candidates.
            for order in &mut self.pending {
                if item.is_none_or(|id| id == order.item.id) {
                    order.mark_ambiguous();
                }
            }
            self.finish_reply();
            return None;
        }
        let listing = int(&body["ShopItemID"])
            .filter(|&id| id > 0)
            .map(ShopItemId);
        let shop = int(&body["ShopID"]).filter(|&id| id > 0).map(ShopId);
        let matches = |order: &Order| {
            item.is_none_or(|id| id == order.item.id)
                && listing.is_none_or(|id| id == order.listing)
                && shop.is_none_or(|id| id == order.shop)
        };
        let candidates = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, order)| matches(order));
        // A partial fill can rule out a smaller request for the same listing.
        // It cannot distinguish an exact match from a larger request.
        let (_, listing) = candidates.clone().next()?;
        let quantity = int(&body["iQty"]).filter(|&qty| {
            qty > 0
                && candidates.clone().all(|(_, o)| o.same_listing(listing))
                && candidates
                    .clone()
                    .any(|(_, o)| o.requested.is_some_and(|n| n >= qty))
        });
        let possible = |o: &Order| {
            quantity
                .zip(o.requested)
                .is_none_or(|(qty, max)| qty <= max)
        };
        let mut candidates = candidates.filter(|(_, o)| possible(o));
        let (index, first) = candidates.next()?;
        let mut watched = index;
        let mut same_listing = true;
        let mut same_quantity = true;
        let mut ambiguous = first.position != Position::Ordered;
        let mut latest = first.sent;
        for (i, other) in candidates {
            latest = other.sent;
            ambiguous |= other.position != Position::Ordered;
            same_listing &= first.same_listing(other);
            same_quantity &= first.requested == other.requested;
            if watched == index && other.receipt.as_ref().is_some_and(|r| r.strong_count() > 0) {
                watched = i;
            }
        }
        let timed_out = latest.saturating_duration_since(first.sent) >= REPLY_TIMEOUT;
        let equivalent = same_listing && same_quantity;
        let order = if (timed_out || ambiguous) && !equivalent {
            // Apply the confirmed item, price and stock once. No individual
            // waiter can claim this reply while multiple sends could explain it.
            let sale = same_listing.then(|| Order {
                receipt: None,
                ..first.clone()
            });
            for order in self
                .pending
                .iter_mut()
                .filter(|o| matches(o) && possible(o))
            {
                order.mark_ambiguous();
            }
            self.finish_reply();
            return sale;
        } else if equivalent
            && first
                .receipt
                .as_ref()
                .map_or(timed_out, |r| r.strong_count() == 0)
        {
            // An abandoned waiter must not consume each subsequent identical retry.
            self.pending.remove(watched)
        } else {
            self.pending.remove(index)
        };
        // An identical retry can settle the same item and price, but cannot
        // establish which send was acknowledged or restart a lost reply's timer.
        if let Some(settled) = &order
            && settled.position != Position::Ordered
            && let Some(retry) = self.pending.iter_mut().find(|candidate| {
                candidate.position == Position::Ordered
                    && candidate.same_listing(settled)
                    && candidate.requested == settled.requested
            })
        {
            retry.position = settled.position;
            retry.limit_wait(settled.expires);
        }
        self.finish_reply();
        order
    }

    fn finish_reply(&mut self) {
        self.outstanding -= 1;
        if self.outstanding == 0 {
            // No more replies can confirm the remaining ambiguous requests.
            for order in self.pending.drain(..) {
                if let Some(receipt) = order.receipt.and_then(|r| r.upgrade()) {
                    let _ = receipt.set(false);
                }
            }
            self.overflow = None;
        } else if self.overflow.is_none() {
            self.reconcile();
        }
    }

    fn reconcile(&mut self) {
        // Ordered requests still need their own replies. Only the remaining
        // slots can be shared by candidates for an anonymous reply.
        let mut due = self.outstanding;
        let mut independent = 0;
        for order in &self.pending {
            match order.position {
                Position::Ordered => due = due.saturating_sub(1),
                Position::Ambiguous => independent += 1,
                Position::Alternative => {}
            }
        }
        if due == 0 {
            self.pending.retain(|o| o.position == Position::Ordered);
            return;
        }

        // A candidate can outlive its original deadline for the duration of
        // its own reply window. Reuse it only if a deadline has disappeared.
        let mut missing = due.saturating_sub(independent);
        let mut deadline = None;
        for order in self
            .pending
            .iter_mut()
            .filter(|o| o.position != Position::Ordered)
        {
            if let Some(limit) = deadline {
                order.position = Position::Alternative;
                order.limit_wait(limit);
                continue;
            }
            if order.position == Position::Alternative {
                if missing == 0 {
                    continue;
                }
                missing -= 1;
                order.position = Position::Ambiguous;
            }
            due -= 1;
            if due == 0 {
                deadline = Some(order.expires);
            }
        }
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
        // Materials buy sets. Currency and stack space are charged per item.
        if let Some(sets) = self.gates.materials.max_sets(inventory, owned) {
            most = most.min(sets.saturating_mul(self.quantity));
        }
        Some(most.clamp(0, 100_000))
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
            required_item: int(&info["reqItems"]).filter(|&id| id > 0).map(ItemId),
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
        requested: Option<i64>,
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
        self.orders.send(Order {
            sent: now,
            expires: now + Orders::RETENTION,
            position: Position::Ordered,
            shop: shop_id,
            listing,
            requested,
            item: OrderedItem {
                id: item,
                listing: row.map(|row| row.wire.clone()),
            },
            price: row.and_then(|row| row.cost.zip(row.coins)),
            receipt: None,
        });
    }

    /// Called immediately after sending, before the next frame is processed.
    pub fn watch_purchase(&mut self) -> PurchaseReceipt {
        let receipt = PurchaseReceipt::default();
        if let Some(order) = self.orders.pending.back_mut() {
            order.receipt = Some(Arc::downgrade(&receipt.0));
        }
        receipt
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
        if item
            .max_buy_quantity(inventory, character)
            .ok_or(Unsupported)?
            < count
            || [Place::Bag, Place::House, Place::Bank]
                .into_iter()
                .any(|place| {
                    inventory.get(place).is_some_and(|stacks| {
                        stacks
                            .by_id(item.item_id)
                            .any(|stack| stack.number("iStk").is_some_and(|max| stack.qty >= max))
                    })
                })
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
        if let Some(receipt) = bought.receipt.and_then(|r| r.upgrade()) {
            let _ = receipt.set(success);
        }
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
