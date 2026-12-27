use std::collections::BTreeMap;

use serde_json::Value;

use super::{Inventory, ItemId, Place::*, Pool, Stacks, int, item_id};

impl Inventory {
    pub fn has_space_for(
        &self,
        row: &Value,
        purchase_qty: Option<i64>,
        outgoing: Option<Pool>,
    ) -> Option<bool> {
        let materials = purchase_qty.map(|_| Materials::parse(row));
        self.has_space_with_costs(row, purchase_qty.zip(materials.as_ref()), outgoing)
    }

    pub(in crate::state) fn has_space_with_costs(
        &self,
        row: &Value,
        purchase: Option<(i64, &Materials)>,
        outgoing: Option<Pool>,
    ) -> Option<bool> {
        let pool = Pool::of(row);
        if pool == Pool::House {
            return Some((self.get(House)?.len() as i64) < self.slots(House)?);
        }
        let bag = self.get(Bag)?;
        let owned = item_id(row).and_then(|id| bag.by_id(id).next());
        if pool == Pool::Class
            || owned.is_some_and(|item| {
                pool == Pool::Misc || item.qty < item.number("iStk").unwrap_or_default()
            })
        {
            return Some(true);
        }
        let mut freed = i64::from(outgoing == Some(pool));
        if let Some((quantity, materials)) = purchase
            && owned.is_none()
        {
            freed += materials.freed_by(bag, pool, row, quantity);
        }
        Some((bag.count(pool) as i64 - freed) < self.slots(Bag)?)
    }
}

// A listing can spend the same stack as a turn-in and as a token. Count
// that stack once both when limiting a purchase and when freeing bag slots.
#[derive(Debug, Default)]
pub(in crate::state) struct Materials(BTreeMap<ItemId, Cost>);

#[derive(Debug, Default)]
struct Cost {
    per_set: i64,
    token: bool,
    turn_in: bool,
}

impl Materials {
    pub(in crate::state) fn parse(row: &Value) -> Self {
        let mut costs = Self::default();
        if let (Some(id), Some(qty)) = (
            int(row, "TokID").filter(|id| *id > 0),
            int(row, "TokQty").filter(|qty| *qty > 0),
        ) {
            let cost = costs.0.entry(ItemId(id)).or_default();
            cost.token = true;
            cost.per_set = qty;
        }
        let parts = &row["turnin"];
        for part in parts
            .as_array()
            .into_iter()
            .flatten()
            .chain(parts.as_object().into_iter().flat_map(|map| map.values()))
        {
            if let (Some(id), Some(qty)) = (item_id(part), int(part, "iQty").filter(|n| *n > 0)) {
                let cost = costs.0.entry(id).or_default();
                cost.per_set = cost.per_set.saturating_add(qty);
                cost.turn_in = true;
            }
        }
        costs
    }

    pub(in crate::state) fn max_sets(
        &self,
        inventory: &Inventory,
        owned: impl Fn(ItemId) -> i64,
    ) -> Option<i64> {
        self.0
            .iter()
            .map(|(&id, cost)| {
                let available = if cost.token {
                    inventory.held_quantity(id.0).max(0)
                } else {
                    owned(id)
                };
                available / cost.per_set
            })
            .min()
    }

    fn freed_by(&self, bag: &Stacks, pool: Pool, row: &Value, quantity: i64) -> i64 {
        const KEPT_AT_ZERO: ItemId = ItemId(45739);
        let held = |id| {
            bag.by_id(id)
                .next()
                .filter(|item| id != KEPT_AT_ZERO && item.pool == pool)
        };
        let sets = (quantity / int(row, "iQty").unwrap_or(1).max(1)).max(1);
        self.0
            .iter()
            .filter(|(id, cost)| {
                held(**id).is_some_and(|item| {
                    (cost.turn_in && item.slot() == crate::EquipmentSlot::CLASS)
                        || item.qty <= cost.per_set.saturating_mul(sets)
                })
            })
            .count() as i64
    }
}
