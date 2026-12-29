use super::{
    ProtocolBackend, Result, field, ids,
    inventory::{find, matches, quantity, row},
    list, object, optional, rank,
};
use crate::{
    bridge::{
        BridgeError, DropsBackend, GameAction, HouseBackend, ItemsBackend, OutfitsBackend,
        TempInventoryBackend, Value, from_json,
    },
    domain::same_name,
};
use mira_protocol::{
    ItemId, World,
    world::{InvCat, Item},
};
use std::collections::HashSet;

pub(super) fn house(w: &World) -> impl Iterator<Item = &Item> {
    w.inventory
        .items
        .iter()
        .filter(|i| i.pool() == InvCat::House)
}

fn temp_row(i: &Item) -> Value {
    object([
        field("itemId", i.id.0),
        field("name", i.name.clone()),
        field("quantity", i.qty),
        field("maxStack", i.max_stack),
    ])
}

impl HouseBackend for ProtocolBackend<'_> {
    fn is_own(&self) -> Result<bool> {
        Ok(self.read(|w| {
            w.room.map_name == "house"
                && w.room
                    .house_owner
                    .as_ref()
                    .is_some_and(|owner| same_name(owner, &w.username))
        }))
    }

    fn get_items(&self) -> Result<Value> {
        Ok(self.read(|w| list(house(w).map(row))))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| optional(house(w).find(|i| matches(i, &selector)).map(row))))
    }

    fn get_quantity(&self, selector: Value) -> Result<i32> {
        Ok(self.read(|w| house(w).find(|i| matches(i, &selector)).map_or(0, quantity)))
    }

    fn get_slots(&self) -> Result<i32> {
        Ok(self.read(|w| w.inventory.house_slots as i32))
    }

    fn get_used_slots(&self) -> Result<i32> {
        Ok(self.read(|w| house(w).count() as i32))
    }

    fn get_available_slots(&self) -> Result<i32> {
        Ok(self.read(|w| {
            w.inventory
                .house_slots
                .saturating_sub(house(w).count() as u32) as i32
        }))
    }
}

impl TempInventoryBackend for ProtocolBackend<'_> {
    fn get_items(&self) -> Result<Value> {
        Ok(self.read(|w| list(w.inventory.temp.iter().map(temp_row))))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| {
            optional(
                w.inventory
                    .temp
                    .iter()
                    .find(|i| matches(i, &selector))
                    .map(temp_row),
            )
        }))
    }

    fn get_quantity(&self, selector: Value) -> Result<i32> {
        Ok(self.read(|w| {
            w.inventory
                .temp
                .iter()
                .find(|i| matches(i, &selector))
                .map_or(0, quantity)
        }))
    }
}

impl ItemsBackend for ProtocolBackend<'_> {
    fn get_enhancement_patterns(&self) -> Result<Value> {
        Ok(object([
            field("1", "Adventurer"),
            field("2", "Fighter"),
            field("3", "Thief"),
            field("4", "Armsman"),
            field("5", "Hybrid"),
            field("6", "Wizard"),
            field("7", "Healer"),
            field("8", "Spellbreaker"),
            field("9", "Lucky"),
            field("10", "Forge"),
            field("11", "Absolution"),
            field("12", "Avarice"),
            field("23", "Depths"),
            field("24", "Vainglory"),
            field("25", "Vim"),
            field("26", "Examen"),
            field("27", "Pneuma"),
            field("28", "Anima"),
            field("29", "Penitence"),
            field("30", "Lament"),
            field("32", "Hearty"),
        ]))
    }

    fn held(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| {
            if w.me().is_none() {
                return Value::Null;
            }
            let i = w
                .inventory
                .temp
                .iter()
                .chain(&w.inventory.items)
                .find(|i| matches(i, &selector));
            object([
                field("itemId", i.map_or(0, |i| i.id.0)),
                field("quantity", i.map_or(0, quantity)),
                field("maxStack", i.map_or(0, |i| i.max_stack)),
            ])
        }))
    }

    fn locate(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| {
            if w.me().is_none() {
                return Value::Null;
            }
            let count = |items: &[Item]| {
                items
                    .iter()
                    .find(|i| matches(i, &selector))
                    .map_or(0, quantity)
            };
            object([
                field("temp", count(&w.inventory.temp)),
                field("inventory", find(w, &selector).map_or(0, quantity)),
                field(
                    "house",
                    house(w).find(|i| matches(i, &selector)).map_or(0, quantity),
                ),
                field(
                    "bank",
                    if w.inventory.bank_loaded {
                        count(&w.inventory.bank)
                    } else {
                        -1
                    },
                ),
            ])
        }))
    }

    fn holdings(&self, wanted: Value) -> Result<Value> {
        let wanted: HashSet<_> = ids(&wanted).map(ItemId).collect();
        Ok(self.read(|w| {
            let inv = &w.inventory;
            let mut rows = Vec::new();
            for (items, bank) in [(&inv.items, false), (&inv.temp, false), (&inv.bank, true)] {
                if bank && !inv.bank_loaded {
                    continue;
                }
                rows.extend(items.iter().filter(|i| wanted.contains(&i.id)).map(|i| {
                    object([
                        field("itemId", i.id.0),
                        field("quantity", quantity(i)),
                        field("bank", bank),
                        field(
                            "rank",
                            optional((i.pool() == InvCat::Class).then(|| rank(i.qty))),
                        ),
                    ])
                }));
            }
            Value::List(rows)
        }))
    }
}

fn offer<'a>(w: &'a World, selector: &Value) -> Option<&'a Item> {
    w.inventory
        .drops
        .iter()
        .find(|i| i.id.0 > 0 && (*selector == Value::Null || matches(i, selector)))
}

impl DropsBackend for ProtocolBackend<'_> {
    fn get_items(&self) -> Result<Value> {
        Ok(self.read(|w| list(w.inventory.drops.iter().map(row))))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| optional(offer(w, &selector).map(row))))
    }

    fn contains(&self, selector: Value, quantity: i32) -> Result<bool> {
        Ok(self.read(|w| {
            w.inventory.drops.iter().any(|i| {
                i.qty >= quantity.max(0) as u32
                    && (selector == Value::Null || matches(i, &selector))
            })
        }))
    }

    fn accept(&self, selector: Value) -> Result<i32> {
        let Some(id) = self.read(|w| {
            offer(w, &selector)
                .or_else(|| {
                    w.inventory
                        .items
                        .iter()
                        .chain(&w.inventory.temp)
                        .find(|i| matches(i, &selector))
                })
                .filter(|i| w.inventory.has_space(i, None))
                .map(|i| i.id)
        }) else {
            return Ok(0);
        };
        self.send(async move |h| h.get_drop(id).await)?;
        Ok(id.0 as i32)
    }

    fn reject(&self, selector: Value) -> Result<bool> {
        let Some(id) = self.read(|w| offer(w, &selector).map(|i| i.id)) else {
            return Ok(false);
        };
        self.connection()?
            .handle
            .reject_drop(id)
            .map_err(|e| self.error(e))?;
        Ok(true)
    }

    fn is_using_custom_drops(&self) -> Result<bool> {
        Ok(false)
    }

    fn toggle_ui(&self) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }
}

impl OutfitsBackend for ProtocolBackend<'_> {
    fn get_names(&self) -> Result<Value> {
        Ok(self.read(|w| list(w.loadouts.keys().cloned().map(Value::String))))
    }

    fn get(&self, name: String) -> Result<Value> {
        let Some(mut fields) = self.read(|w| w.loadouts.get(&name).cloned()) else {
            return Ok(Value::Null);
        };
        fields.insert("name".into(), name.into());
        Ok(from_json(fields.into()))
    }

    fn is_equipped(&self, item_ids: Value) -> Result<bool> {
        Ok(self.read(|w| {
            ids(&item_ids).all(|id| w.inventory.item(ItemId(id)).is_some_and(|i| i.equipped))
        }))
    }

    fn equip(&self, name: String, keep_colors: bool) -> Result<bool> {
        if !self.read(|w| w.loadouts.contains_key(&name)) {
            return Ok(false);
        }
        self.send_action(GameAction::EquipLoadout, async move |h| {
            h.equip_loadout(&name, keep_colors).await
        })
    }

    fn wear(&self, name: String, keep_colors: bool) -> Result<bool> {
        if !self.read(|w| w.loadouts.contains_key(&name)) {
            return Ok(false);
        }
        self.send_action(GameAction::WearLoadout, async move |h| {
            h.wear_loadout(&name, keep_colors).await
        })
    }
}
