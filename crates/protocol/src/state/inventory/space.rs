use serde_json::Value;

use super::{Inventory, ItemId, Place::*, Pool, Stacks, int, item_id};

impl Inventory {
    pub fn has_space_for(
        &self,
        row: &Value,
        purchase_qty: Option<i64>,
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
        if let Some(quantity) = purchase_qty
            && owned.is_none()
        {
            freed += freed_by(bag, pool, row, quantity);
        }
        Some((bag.count(pool) as i64 - freed) < self.slots(Bag)?)
    }
}

fn freed_by(bag: &Stacks, pool: Pool, row: &Value, quantity: i64) -> i64 {
    const KEPT_AT_ZERO: ItemId = ItemId(45739);
    let held = |id| {
        bag.by_id(id)
            .next()
            .filter(|item| id != KEPT_AT_ZERO && item.pool == pool)
    };
    let sets = (quantity / int(row, "iQty").unwrap_or(1).max(1)).max(1);
    let token = int(row, "TokID").filter(|id| *id > 0).map(ItemId);
    let tokens = int(row, "TokQty")
        .unwrap_or_default()
        .max(0)
        .saturating_mul(sets);
    let mut counted = false;
    let mut freed = 0;
    if let Some(parts) = row["turnin"].as_array() {
        for part in parts {
            let Some(id) = item_id(part) else { continue };
            let mut cost = int(part, "iQty").unwrap_or_default().saturating_mul(sets);
            if token == Some(id) {
                cost = cost.saturating_add(tokens);
                counted = true;
            }
            if held(id)
                .is_some_and(|item| item.slot() == crate::EquipmentSlot::CLASS || item.qty <= cost)
            {
                freed += 1;
            }
        }
    }
    if !counted && tokens > 0 && token.and_then(held).is_some_and(|item| item.qty <= tokens) {
        freed += 1;
    }
    freed
}
