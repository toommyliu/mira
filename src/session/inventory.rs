mod rows;
mod skua;
#[cfg(test)]
mod tests;

use mira_protocol::{
    AreaId, ItemId,
    state::inventory::{
        Inventory,
        Place::{self, *},
        Pool, Stack, Stacks,
    },
    wire::encode,
};
use tokio::time::Instant;

use crate::bridge::{BridgeError, Value, packets::wire, rows::object};
use rows::number;

#[derive(Clone, Copy)]
enum Selector<'a> {
    Id(ItemId),
    Name(&'a str),
}

impl<'a> Selector<'a> {
    fn parse(arg: &'a Value) -> Option<Self> {
        let Value::Object(fields) = arg else {
            return None;
        };
        if let Some(name) = fields.get("name") {
            return match name {
                Value::String(name) => Some(Self::Name(name)),
                _ => None,
            };
        }
        Some(Self::Id(item_id(fields.get("itemId")?)?))
    }

    fn find(self, stacks: &Stacks) -> Option<&Stack> {
        match self {
            Self::Id(id) => stacks.by_id(id).next(),
            Self::Name(name) => stacks.by_name(name).next(),
        }
    }
}

fn integer(arg: &Value) -> Option<i64> {
    match arg {
        Value::Number(n) => wire::whole(*n),
        _ => None,
    }
}

fn item_id(arg: &Value) -> Option<ItemId> {
    integer(arg).map(ItemId)
}

// Unavailable rows fall through to Flash. Lite answers supported reads with
// their out-of-game values, without marking a missing snapshot as loaded.
struct View<'a> {
    source: &'a Inventory,
    lite: bool,
}

impl View<'_> {
    fn get(&self, place: Place) -> Option<&Stacks> {
        static EMPTY: std::sync::LazyLock<Stacks> = std::sync::LazyLock::new(Stacks::default);
        self.source
            .get(place)
            .or_else(|| self.lite.then(|| &*EMPTY))
    }

    fn slots(&self, place: Place) -> Option<i64> {
        self.source.slots(place).or(self.lite.then_some(0))
    }

    fn used(&self, place: Place, pool: Pool) -> Option<i64> {
        match place {
            Bag => Some(self.get(Bag)?.count(pool) as i64),
            Bank => self.source.bank_count().or(self.lite.then_some(0)),
            House => Some(self.get(House)?.len() as i64),
            _ => None,
        }
    }
}

pub(super) fn read(
    source: &Inventory,
    callback: &str,
    args: &[Value],
    lite: bool,
) -> Option<Value> {
    let inventory = View { source, lite };
    let (namespace, op) = callback.split_once('.')?;
    if matches!(namespace, "flash" | "skua") {
        return skua::read(&inventory, callback, args);
    }
    if namespace == "items" {
        return holdings(source, op, args, lite);
    }
    if callback == "outfits.isEquipped"
        && let [Value::List(ids)] = args
    {
        let bag = inventory.get(Bag)?;
        return Some(Value::Bool(ids.iter().all(|arg| {
            item_id(arg)
                .and_then(|id| bag.by_id(id).next())
                .is_some_and(|item| item.flag("bEquip"))
        })));
    }
    let place = match namespace {
        "inventory" => Bag,
        "tempInventory" => Temp,
        "house" => House,
        "bank" => Bank,
        "drops" => Drops,
        _ => return None,
    };

    Some(match (op, args) {
        ("getSlots", []) => number(inventory.slots(place)?),
        ("getUsedSlots" | "getAvailableSlots", _) => {
            let pool = if matches!(args, [Value::String(kind)] if kind == "misc") {
                Pool::Misc
            } else {
                Pool::Bag
            };
            let used = inventory.used(place, pool)?;
            number(if op == "getUsedSlots" {
                used
            } else {
                inventory.slots(place)?.saturating_sub(used).max(0)
            })
        }
        ("getItems", []) => Value::List(
            inventory
                .get(place)?
                .iter()
                .map(|item| rows::row(place, item))
                .collect(),
        ),
        ("getBoostCandidates", []) if matches!(place, Bag | Bank) => Value::List(
            inventory
                .get(place)?
                .iter()
                .filter_map(rows::boost_candidate)
                .collect(),
        ),
        ("bestEnhancedItem", [Value::Object(wanted)]) if place == Bag => {
            rows::best_enhanced(inventory.get(Bag)?, wanted)
        }
        ("contains", [arg, qty]) if place == Drops => {
            let stacks = inventory.get(Drops)?;
            let minimum = integer(qty)?;
            let selector = if matches!(arg, Value::Null) {
                None
            } else {
                Some(Selector::parse(arg)?)
            };
            Value::Bool(has_drop(stacks, selector, minimum))
        }
        ("getItem" | "getQuantity" | "hasItem" | "isEquipped", [arg]) => {
            let item = Selector::parse(arg)?.find(inventory.get(place)?);
            match op {
                "getItem" => item.map_or(Value::Null, |item| rows::row(place, item)),
                "getQuantity" if matches!(place, Bag | Temp | House) => {
                    number(item.map_or(0, Stack::quantity))
                }
                "hasItem" if place == Bag => Value::Bool(item.is_some()),
                "isEquipped" if place == Bag => {
                    Value::Bool(item.is_some_and(|item| item.flag("bEquip")))
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn has_drop(drops: &Stacks, selector: Option<Selector<'_>>, min: i64) -> bool {
    let enough = |item: &Stack| item.qty >= min;
    match selector {
        Some(Selector::Id(id)) => drops.by_id(id).any(enough),
        Some(Selector::Name(name)) => drops.by_name(name).any(enough),
        None => drops.iter().any(enough),
    }
}

fn holdings(inventory: &Inventory, op: &str, args: &[Value], lite: bool) -> Option<Value> {
    if !inventory.loaded() {
        return match op {
            "held" | "locate" if lite => Some(Value::Null),
            "holdings" if lite => Some(Value::List(Vec::new())),
            _ => None,
        };
    }
    Some(match (op, args) {
        ("held", [arg]) => {
            let selector = Selector::parse(arg)?;
            let item = [Temp, Bag, House]
                .into_iter()
                .find_map(|place| selector.find(inventory.get(place)?));
            object([
                ("itemId", number(item.map_or(0, |i| i.id.0))),
                ("quantity", number(item.map_or(0, Stack::quantity))),
                (
                    "maxStack",
                    number(item.and_then(|i| i.number("iStk")).unwrap_or_default()),
                ),
            ])
        }
        ("locate", [arg]) => {
            let selector = Selector::parse(arg)?;
            let quantity = |place| {
                number(
                    inventory
                        .get(place)
                        .map_or(-1, |items| selector.find(items).map_or(0, Stack::quantity)),
                )
            };
            object([
                ("temp", quantity(Temp)),
                ("inventory", quantity(Bag)),
                ("house", quantity(House)),
                ("bank", quantity(Bank)),
            ])
        }
        ("holdings", [Value::List(ids)]) => {
            let ids: Vec<_> = ids.iter().filter_map(item_id).collect();
            let mut rows = Vec::new();
            for place in [Bag, Temp, House, Bank] {
                let Some(stacks) = inventory.get(place) else {
                    continue;
                };
                rows.extend(stacks.matching_ids(&ids).map(|item| {
                    object([
                        ("itemId", number(item.id.0)),
                        ("quantity", number(item.quantity())),
                        ("bank", Value::Bool(place == Bank)),
                        ("rank", item.class_rank().map_or(Value::Null, number)),
                    ])
                }));
            }
            Value::List(rows)
        }
        _ => return None,
    })
}

pub(super) fn action(
    inventory: &mut Inventory,
    area: AreaId,
    callback: &str,
    args: &[Value],
    gear_locked: bool,
    send: impl FnOnce(String) -> Result<(), BridgeError>,
) -> Option<Result<Value, BridgeError>> {
    let refused = Some(Ok(Value::Bool(false)));
    let packet = match (callback, args) {
        ("drops.reject", [arg]) => {
            let id = Selector::parse(arg)?
                .find(inventory.get(Drops)?)
                .map(|item| item.id);
            return Some(Ok(Value::Bool(id.is_some_and(|id| {
                inventory.reject_drop(id, Instant::now().into_std())
            }))));
        }
        ("skua.rejectExcept", [Value::String(keep)]) => {
            inventory.get(Drops)?;
            reject_except(inventory, keep);
            return Some(Ok(Value::String("true".into())));
        }
        ("drops.accept", [arg]) => {
            let Some(id) = Selector::parse(arg)?
                .find(inventory.get(Drops)?)
                .map(|drop| drop.id)
            else {
                return Some(Ok(number(0)));
            };
            // Each caller already subscribed to getDrop, so they can share one reply.
            let requested = inventory.accept_drop(id, Instant::now().into_std(), || {
                send(encode::get_drop(area, id))
            });
            return Some(requested.map(|waiting| number(if waiting { id.0 } else { 0 })));
        }
        ("bank.deposit", [arg]) | ("bank.swap", [arg, _]) => {
            let pick = Selector::parse(arg)?;
            let bag = inventory.get(Bag)?;
            let mut carried = pick.find(bag);
            if carried.is_none() && callback == "bank.deposit" {
                carried = pick.find(inventory.get(House)?);
            }
            let Some(item) = carried else { return refused };
            let Some(character) = item.char_id else {
                return refused;
            };
            if item.pool == Pool::Class || item.flag("bEquip") {
                return refused;
            }
            let needs_room = !item.flag("bCoins")
                && inventory
                    .bank_count()
                    .zip(inventory.slots(Bank))
                    .is_some_and(|(used, slots)| used >= slots);
            if callback == "bank.swap" {
                let Some(banked) = inventory
                    .get(Bank)
                    .and_then(|bank| Selector::parse(&args[1])?.find(bank))
                else {
                    return refused;
                };
                let Some(bank_character) = banked.char_id else {
                    return refused;
                };
                let full = match banked.pool {
                    Pool::Misc if item.pool != Pool::Misc => {
                        inventory.has_space_for(banked.wire(), None, None) == Some(false)
                    }
                    Pool::Bag if item.pool != Pool::Bag => inventory
                        .slots(Bag)
                        .is_some_and(|slots| bag.count(Pool::Bag) as i64 >= slots),
                    _ => false,
                };
                if needs_room && banked.flag("bCoins") || full {
                    return refused;
                }
                encode::bank_swap_inv(area, item.id, character, banked.id, bank_character)
            } else {
                if needs_room {
                    return refused;
                }
                encode::bank_from_inv(area, item.id, character)
            }
        }
        ("bank.withdraw", [arg]) => {
            let Some(item) = inventory
                .get(Bank)
                .and_then(|bank| Selector::parse(arg)?.find(bank))
            else {
                return refused;
            };
            let Some(character) = item.char_id else {
                return refused;
            };
            if inventory.has_space_for(item.wire(), None, None) == Some(false) {
                return refused;
            }
            encode::bank_to_inv(area, item.id, character)
        }
        ("inventory.equip" | "inventory.unequip" | "inventory.use" | "inventory.wear", [arg]) => {
            let Some(item) = Selector::parse(arg)?.find(inventory.get(Bag)?) else {
                return refused;
            };
            if gear_locked && !item.usable() {
                return refused;
            }
            let equipped = item.flag("bEquip");
            let slot = item.slot();
            let link = item.text("sLink");
            match callback {
                "inventory.use" if item.server_use() => encode::use_item(area, item.id),
                "inventory.wear"
                    if item.wire().get("bWear").is_some()
                        && !item.flag("bWear")
                        && inventory.can_wear(item) =>
                {
                    encode::wear_item(area, item.id)
                }
                "inventory.equip" if inventory.can_equip(item) => {
                    if item.usable() {
                        if link.is_empty() || link.eq_ignore_ascii_case("none") {
                            return refused;
                        }
                        let id = item.id;
                        let numeric = item.wire()["sMeta"].as_i64().map(|value| value.to_string());
                        let meta = numeric.as_deref().unwrap_or_else(|| item.text("sMeta"));
                        if link.contains(['%', '\0']) || meta.contains(['%', '\0']) {
                            return refused;
                        }
                        let packet = encode::geia(area, link, meta, id);
                        return Some(send(packet).map(|()| {
                            inventory.set_consumable(Some(id));
                            Value::Bool(true)
                        }));
                    }
                    if equipped
                        || (slot.needs_enhancement()
                            && item.number("EnhID").unwrap_or_default() <= 0)
                    {
                        return refused;
                    }
                    encode::equip_item(area, item.id)
                }
                "inventory.unequip" if equipped && slot.can_unequip() => {
                    if item.usable() {
                        inventory.set_consumable(None);
                        return Some(Ok(Value::Bool(true)));
                    }
                    encode::unequip_item(area, item.id)
                }
                _ => return refused,
            }
        }
        _ => return None,
    };
    Some(send(packet).map(|()| Value::Bool(true)))
}

pub(super) fn observe_local(
    inventory: &mut Inventory,
    callback: &str,
    args: &[Value],
    reply: &Value,
) {
    match (callback, args, reply) {
        ("drops.reject", [arg], Value::Bool(true)) => {
            if let Some(id) = Selector::parse(arg)
                .and_then(|selector| Some(selector.find(inventory.get(Drops)?)?.id))
            {
                inventory.reject_drop(id, Instant::now().into_std());
            }
        }
        ("skua.rejectExcept", [Value::String(keep)], Value::String(result)) if result == "true" => {
            reject_except(inventory, keep)
        }
        ("inventory.equip" | "inventory.unequip", [arg], Value::Bool(true)) => {
            if let Some(item) =
                Selector::parse(arg).and_then(|selector| selector.find(inventory.get(Bag)?))
                && item.usable()
            {
                inventory.set_consumable((callback == "inventory.equip").then_some(item.id));
            }
        }
        _ => {}
    }
}

fn reject_except(inventory: &mut Inventory, keep: &str) {
    let Some(drops) = inventory.get(Drops) else {
        return;
    };
    let rejected: Vec<_> = drops
        .iter()
        .filter(|item| {
            let name = item.name().to_lowercase();
            !keep.split(',').any(|kept| kept == name)
        })
        .map(|item| item.id)
        .collect();
    let now = Instant::now().into_std();
    for id in rejected {
        inventory.reject_drop(id, now);
    }
}
