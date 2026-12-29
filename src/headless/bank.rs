use super::{
    ProtocolBackend, Result,
    inventory::{boosts, find, matches, row},
    list, optional,
};
use crate::bridge::{BankBackend, Value};
use mira_protocol::world::{InvCat, Inventory, Item};

fn banked<'a>(inv: &'a Inventory, selector: &Value) -> Option<&'a Item> {
    inv.bank.iter().find(|i| matches(i, selector))
}

fn can_store(inv: &Inventory, item: &Item, frees_slot: bool) -> bool {
    !item.equipped
        && item.pool() != InvCat::Class
        && (item.coins || frees_slot || inv.bank_count < inv.bank_slots)
}

impl BankBackend for ProtocolBackend<'_> {
    fn get_items(&self) -> Result<Value> {
        Ok(self.read(|w| list(w.inventory.bank.iter().map(row))))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| optional(banked(&w.inventory, &selector).map(row))))
    }

    fn get_boost_candidates(&self) -> Result<Value> {
        Ok(self.read(|w| boosts(w.inventory.bank.iter())))
    }

    fn get_slots(&self) -> Result<i32> {
        Ok(self.read(|w| w.inventory.bank_slots as i32))
    }

    fn get_used_slots(&self) -> Result<i32> {
        Ok(self.read(|w| w.inventory.bank_count as i32))
    }

    fn get_available_slots(&self) -> Result<i32> {
        Ok(self.read(|w| {
            w.inventory
                .bank_slots
                .saturating_sub(w.inventory.bank_count) as i32
        }))
    }

    fn is_loaded(&self) -> Result<bool> {
        Ok(self.read(|w| w.inventory.bank_loaded))
    }

    fn is_open(&self) -> Result<bool> {
        Ok(self
            .connection()
            .is_ok_and(|link| link.client.bank_open.get())
            && self.is_loaded()?)
    }

    fn load_items(&self) -> Result<()> {
        let (loaded, character) = self.read(|w| (w.inventory.bank_loaded, w.char_id));
        if loaded || self.connection()?.client.loading_bank.get() {
            return Ok(());
        }
        if character.is_none() {
            return Err(self.error(mira_protocol::session::ActionError::NotReady));
        }
        self.send_once(|client| &client.loading_bank, async |h| h.load_bank().await)
    }

    fn open(&self) -> Result<bool> {
        self.load_items()?;
        self.connection()?.client.bank_open.set(true);
        Ok(true)
    }

    fn deposit(&self, selector: Value) -> Result<bool> {
        let Some(id) = self.read(|w| {
            w.inventory
                .items
                .iter()
                .find(|i| matches(i, &selector))
                .filter(|i| can_store(&w.inventory, i, false))
                .map(|i| i.id)
        }) else {
            return Ok(false);
        };
        self.send(async move |h| h.bank_from_inv(id).await)?;
        Ok(true)
    }

    fn withdraw(&self, selector: Value) -> Result<bool> {
        let Some(id) = self.read(|w| {
            banked(&w.inventory, &selector)
                .filter(|i| w.inventory.has_space(i, None))
                .map(|i| i.id)
        }) else {
            return Ok(false);
        };
        self.send(async move |h| h.bank_to_inv(id).await)?;
        Ok(true)
    }

    fn swap(&self, inventory_selector: Value, bank_selector: Value) -> Result<bool> {
        let Some((from, to)) = self.read(|w| {
            let inv = &w.inventory;
            let from = find(w, &inventory_selector)?;
            let to = banked(inv, &bank_selector)?;
            (can_store(inv, from, !to.coins)
                && from.char_item_id.is_some()
                && to.char_item_id.is_some()
                && inv.has_space(to, Some(from.id)))
            .then_some((from.id, to.id))
        }) else {
            return Ok(false);
        };
        self.send(async move |h| h.bank_swap_inv(from, to).await)?;
        Ok(true)
    }
}
