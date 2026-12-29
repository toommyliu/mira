use super::{ProtocolBackend, Result, field, list, object, optional, rank};
use crate::{
    bridge::{GameAction, InventoryBackend, Value},
    domain::same_name,
};
use mira_protocol::{
    AreaId, World,
    world::{InvCat, Item},
};

pub(super) fn matches(item: &Item, selector: &Value) -> bool {
    let Value::Object(fields) = selector else {
        return false;
    };
    match fields.get("name") {
        Some(Value::String(name)) => same_name(&item.name, name),
        None => fields.get("itemId") == Some(&Value::Number(item.id.0 as f64)),
        _ => false,
    }
}

pub(super) fn bag(w: &World) -> impl Iterator<Item = &Item> {
    w.inventory
        .items
        .iter()
        .filter(|i| i.pool() != InvCat::House)
}

pub(super) fn find<'a>(w: &'a World, selector: &Value) -> Option<&'a Item> {
    bag(w).find(|i| matches(i, selector))
}

pub(super) fn quantity(item: &Item) -> i32 {
    if item.pool() == InvCat::Class {
        1
    } else {
        item.qty as i32
    }
}

fn gear_boost(entry: &str) -> Option<Value> {
    let (label, ratio) = entry.split_once(':')?;
    let ratio = ratio.trim().parse::<f64>().ok()?;
    if !ratio.is_finite() || ratio <= 1. {
        return None;
    }
    let percent = ((ratio - 1.) * 100.).round();
    let label = label.trim().to_ascii_lowercase();
    let kind = match label.as_str() {
        "cp" => "classPoints",
        "gold" => "gold",
        "rep" => "rep",
        "exp" => "xp",
        "dmgall" | "undead" | "human" | "chaos" | "dragonkin" | "orc" | "drakath" | "elemental" => {
            return Some(object([
                field("kind", "damage"),
                field("percent", percent),
                field(
                    "against",
                    if label == "dmgall" {
                        "all".to_owned()
                    } else {
                        label
                    },
                ),
            ]));
        }
        _ => return None,
    };
    Some(object([field("kind", kind), field("percent", percent)]))
}

pub(super) fn row(item: &Item) -> Value {
    let enh = item.enhancement;
    let class = (item.pool() == InvCat::Class).then_some(item.qty);
    let pool = match item.pool() {
        InvCat::Class => "class",
        InvCat::Misc => "misc",
        InvCat::House => "house",
        InvCat::Bag => "bag",
    };
    object([
        field("itemId", item.id.0),
        field("charItemId", optional(item.char_item_id.map(|id| id.0))),
        field("name", item.name.clone()),
        field("description", item.description.clone()),
        field("quantity", quantity(item)),
        field("maxStack", item.max_stack),
        field("category", item.kind.clone()),
        field("slot", item.slot.clone()),
        field("link", item.link.clone()),
        field("meta", item.meta.clone()),
        field("boosts", list(item.meta.split(',').filter_map(gear_boost))),
        field("file", item.file.clone()),
        field("equipped", item.equipped),
        field("wearable", item.wearable),
        field("worn", item.worn),
        field("member", item.member),
        field("coins", item.coins),
        field("pool", pool),
        field("classRank", optional(class.map(rank))),
        field("classPoints", optional(class)),
        field("enhId", optional(enh.map(|e| e.id))),
        field("enhLevel", optional(enh.map(|e| e.level))),
        field("enhPatternId", optional(enh.map(|e| e.pattern))),
        field("enhProcId", optional(enh.and_then(|e| e.proc_id))),
        field("enhDps", optional(enh.map(|e| e.dps))),
        field("enhRange", optional(enh.map(|e| e.range))),
        field("enhRarity", optional(enh.map(|e| e.rarity))),
    ])
}

pub(super) fn boosts<'a>(items: impl Iterator<Item = &'a Item>) -> Value {
    list(
        items
            .filter(|i| i.kind.eq_ignore_ascii_case("serveruse"))
            .map(|i| {
                object([
                    field("itemId", i.id.0),
                    field("name", i.name.clone()),
                    field("quantity", i.qty),
                    field("category", i.kind.clone()),
                    field("link", i.link.clone()),
                ])
            }),
    )
}

pub(super) fn used(w: &World, pool: &str) -> i32 {
    let pool = if pool == "misc" {
        InvCat::Misc
    } else {
        InvCat::Bag
    };
    w.inventory
        .items
        .iter()
        .filter(|i| i.pool() == pool)
        .count() as i32
}

fn can_change(w: &World) -> bool {
    w.room.pvp_team.is_none() && w.me().is_some_and(|me| me.vitals.state == Some(1))
}

impl InventoryBackend for ProtocolBackend<'_> {
    fn get_items(&self) -> Result<Value> {
        Ok(self.read(|w| list(bag(w).map(row))))
    }

    fn get_item(&self, selector: Value) -> Result<Value> {
        Ok(self.read(|w| optional(find(w, &selector).map(row))))
    }

    fn get_quantity(&self, selector: Value) -> Result<i32> {
        Ok(self.read(|w| find(w, &selector).map_or(0, quantity)))
    }

    fn has_item(&self, selector: Value) -> Result<bool> {
        Ok(self.read(|w| find(w, &selector).is_some()))
    }

    fn is_equipped(&self, selector: Value) -> Result<bool> {
        Ok(self.read(|w| find(w, &selector).is_some_and(|i| i.equipped)))
    }

    fn get_boost_candidates(&self) -> Result<Value> {
        Ok(self.read(|w| boosts(bag(w))))
    }

    fn get_slots(&self) -> Result<i32> {
        Ok(self.read(|w| w.inventory.bag_slots as i32))
    }

    fn get_used_slots(&self, pool: String) -> Result<i32> {
        Ok(self.read(|w| used(w, &pool)))
    }

    fn get_available_slots(&self, pool: String) -> Result<i32> {
        Ok(self.read(|w| (w.inventory.bag_slots as i32 - used(w, &pool)).max(0)))
    }

    fn best_enhanced_item(&self, wanted: Value) -> Result<i32> {
        let Value::Object(wanted) = wanted else {
            return Ok(0);
        };
        Ok(self.read(|w| {
            bag(w)
                .filter_map(|item| {
                    let Value::Object(kind) = wanted.get(&item.slot)? else {
                        return None;
                    };
                    let enh = item.enhancement?;
                    (kind.get("patternId") == Some(&enh.pattern.into())
                        && kind.get("procId") == Some(&enh.proc_id.unwrap_or_default().into()))
                    .then_some((enh.level, item.id))
                })
                .min_by_key(|(level, _)| std::cmp::Reverse(*level))
                .map_or(0, |(_, id)| id.0 as i32)
        }))
    }

    fn equip(&self, selector: Value) -> Result<bool> {
        let Some((id, usable)) = self.read(|w| {
            let item = find(w, &selector)?;
            if !can_change(w)
                || (item.member && w.member_days < 0)
                || item
                    .enhancement
                    .is_some_and(|e| e.level > w.me().map_or(0, |p| p.level))
            {
                return None;
            }
            if item.kind == "Item" {
                return Some((item.id, Some((item.link.clone(), item.meta.clone()))));
            }
            (!item.equipped
                && (item.enhancement.is_some()
                    || matches!(item.slot.as_str(), "mi" | "co" | "pe" | "am")))
            .then_some((item.id, None))
        }) else {
            return Ok(false);
        };
        if let Some((link, meta)) = usable {
            self.send(async move |h| h.geia(&link, Some(&meta), id).await)?;
            Ok(true)
        } else {
            self.send_action(GameAction::EquipItem, async move |h| h.equip_item(id).await)
        }
    }

    fn unequip(&self, selector: Value) -> Result<bool> {
        let Some((id, usable)) = self.read(|w| {
            let item = find(w, &selector)?;
            (item.equipped && can_change(w) && !matches!(item.slot.as_str(), "Weapon" | "ar"))
                .then_some((item.id, item.kind == "Item"))
        }) else {
            return Ok(false);
        };
        if usable {
            self.connection()?
                .handle
                .unequip_consumable(id)
                .map_err(|e| self.error(e))?;
            Ok(true)
        } else {
            self.send_action(GameAction::UnequipItem, async move |h| {
                h.unequip_item(id).await
            })
        }
    }

    fn wear(&self, selector: Value) -> Result<bool> {
        let Some(id) = self.read(|w| {
            find(w, &selector)
                .filter(|i| i.wearable && !i.worn && (!i.member || w.member_days >= 0))
                .map(|i| i.id)
        }) else {
            return Ok(false);
        };
        self.send_action(GameAction::WearItem, async move |h| h.wear_item(id).await)
    }

    fn r#use(&self, selector: Value) -> Result<bool> {
        let Some(id) = self.read(|w| {
            find(w, &selector)
                .filter(|i| {
                    i.kind.eq_ignore_ascii_case("serveruse")
                        || i.link.eq_ignore_ascii_case("elixir")
                        || i.link.eq_ignore_ascii_case("tonic")
                })
                .map(|i| i.id)
        }) else {
            return Ok(false);
        };
        self.send(async move |h| h.use_item(id, Some(AreaId(-1))).await)?;
        Ok(true)
    }
}
