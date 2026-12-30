use std::collections::BTreeMap;

use mira_protocol::{
    ItemId, MonMapId, QuestId, ShopItemId, World,
    encode::Target,
    flex,
    world::{Aura, Auras, InvCat, Item, Listing, Monster},
};
use serde::Deserialize;

use super::super::{
    ProtocolBackend, Result, combat, field,
    inventory::{bag, used},
    items::house,
    object, rank,
    world::definition,
};
use super::rows;
use crate::{
    bridge::{AuthBackend, CombatBackend, PacketsBackend, PlayerBackend, SkuaBackend, Value},
    domain::{Readiness, same_name},
};

const NO_MONSTER: &str = "Error: Couldn't get Monster Object Tree";

fn playing(w: &World) -> bool {
    matches!(w.me().and_then(|p| p.vitals.state), Some(1 | 2))
}

fn targeting_self(w: &World) -> bool {
    matches!(w.target, Some(Target::Player(id)) if Some(id) == w.uid)
}

fn has_target(w: &World) -> bool {
    let vitals = match w.target {
        Some(Target::Monster(id)) => w.room.monsters.get(&id).map(|m| m.vitals),
        Some(Target::Player(id)) => combat::player(w, id).map(|p| p.vitals),
        None => None,
    };
    vitals.is_some_and(|v| v.hp.unwrap_or_default() > 0 && v.state.unwrap_or_default() > 0)
}

fn cooldown(w: &World, now: i64) -> i64 {
    w.skills
        .gcd_until_ms
        .unwrap_or_default()
        .saturating_sub(now)
        .max(0)
}

fn subject_auras<'a>(w: &'a World, subject: &str) -> Option<&'a Auras> {
    if subject == "Self" {
        Some(&w.me()?.auras)
    } else {
        combat::target_auras(w)
    }
}

fn applied<'a>(w: &'a World, subject: &str) -> Option<&'a Auras> {
    if subject != "Self" && !matches!(w.target, Some(Target::Monster(_))) {
        return None;
    }
    subject_auras(w, subject)
}

fn active(auras: Option<&Auras>, now: i64) -> impl Iterator<Item = &Aura> {
    auras
        .into_iter()
        .flat_map(move |a| a.active(now))
        .filter(|a| !a.name.as_str().is_empty())
}

#[derive(Deserialize)]
struct ItemQuery {
    #[serde(rename = "ItemID")]
    id: Option<ItemId>,
    #[serde(rename = "ShopItemID")]
    listing: Option<ShopItemId>,
    #[serde(rename = "sType")]
    kind: Option<String>,
    #[serde(rename = "bHouse", default, deserialize_with = "flex::opt_bool")]
    house: Option<bool>,
    #[serde(rename = "sMeta", default)]
    meta: serde_json::Value,
}

impl ItemQuery {
    fn pool(&self) -> InvCat {
        InvCat::classify(
            self.kind.as_deref().unwrap_or_default(),
            &Item::read_meta(&self.meta),
            self.house.unwrap_or_default(),
        )
    }

    fn fits(&self, w: &World, quantity: u32, purchase: bool, outgoing: Option<ItemId>) -> bool {
        let inv = &w.inventory;
        let listing = self.id.and_then(|id| listing(w, id, self.listing));
        let item = self.id.and_then(|id| {
            inv.bank
                .iter()
                .chain(&inv.drops)
                .chain(&inv.items)
                .find(|i| i.id == id)
        });
        let incoming = if purchase {
            listing.map(|l| &l.item).or(item)
        } else {
            item.or_else(|| listing.map(|l| &l.item))
        };
        let pool = incoming.map_or_else(|| self.pool(), Item::pool);
        if pool == InvCat::House {
            // Skua requires a free house slot even for stacks and swaps.
            return inv.has_space_in(pool, None, None);
        }
        if purchase && let Some(row) = listing {
            return inv.has_space_for_purchase(row, quantity);
        }
        inv.has_space_in(pool, incoming.map(|i| i.id), outgoing)
    }
}

fn listing(w: &World, id: ItemId, shop_item: Option<ShopItemId>) -> Option<&Listing> {
    w.shop
        .as_ref()?
        .items
        .iter()
        .find(|l| l.item.id == id && shop_item.is_none_or(|wanted| wanted == l.id))
}

fn unmet(w: &World, row: &Listing, quantity: i32) -> Vec<String> {
    if quantity != -1 && quantity <= 0 {
        return vec!["Purchase quantity must be positive.".into()];
    }
    let mut missing = Vec::new();
    let item = &row.item;
    if item.quest_slot >= 0
        && w.progress
            .value(item.quest_slot as u32)
            .map_or(-1, i64::from)
            < i64::from(item.quest_value)
    {
        missing.push("Quest requirement not met.".into());
    }
    for (id, count) in row.requirements(quantity.max(1) as u32) {
        let owned = w.inventory.item(id);
        let shortage = count.saturating_sub(owned.map_or(0, |i| i.qty));
        if shortage > 0 {
            let name = row
                .turn_in
                .iter()
                .chain(&row.token)
                .rev()
                .find(|m| m.id == id && !m.name.is_empty())
                .map(|m| &m.name)
                .or_else(|| owned.map(|i| &i.name).filter(|n| !n.is_empty()));
            missing.push(match name {
                Some(name) => format!("Missing {shortage} x {name} in inventory."),
                None => format!("Missing {shortage} x Item #{id} in inventory."),
            });
        }
    }
    missing
}

impl ProtocolBackend<'_> {
    fn quest_rows(&self, completed: bool) -> Result<Option<String>> {
        self.read(|w| {
            let rows = w.quests.values().filter_map(|q| {
                let status = rows::status(w, q)?;
                (!completed || status == "c").then(|| rows::quest(q, Some(status)))
            });
            self.json(rows.collect::<Vec<_>>())
        })
    }

    fn monster_rows(&self, include: impl Fn(&str, &str) -> bool) -> Result<Option<String>> {
        self.read(|w| {
            let cell = w.me().map_or("", |p| p.cell.as_str());
            let rows = w
                .room
                .monsters
                .iter()
                .filter(|(_, m)| include(&m.cell, cell))
                .filter_map(|(&id, m)| rows::monster(w, id, m));
            self.json(rows.collect::<Vec<_>>())
        })
    }

    fn matching_items(
        &self,
        path: &str,
        matches: impl Fn(&Item) -> bool,
    ) -> Result<Option<String>> {
        self.read(|w| {
            if path == "world.shopinfo.items" {
                let listings = w
                    .shop
                    .iter()
                    .flat_map(|s| &s.items)
                    .filter(|l| matches(&l.item))
                    .map(rows::listing);
                return self.json(listings.collect::<Vec<_>>());
            }
            let items = match path {
                "world.myAvatar.items" => bag(w)
                    .filter(|i| matches(i))
                    .map(rows::item)
                    .collect::<Vec<_>>(),
                "world.myAvatar.houseitems" => {
                    house(w).filter(|i| matches(i)).map(rows::item).collect()
                }
                "world.myAvatar.tempitems" => w
                    .inventory
                    .temp
                    .iter()
                    .filter(|i| matches(i))
                    .map(rows::item)
                    .collect(),
                "world.bankinfo.items" => w
                    .inventory
                    .bank
                    .iter()
                    .filter(|i| matches(i))
                    .map(rows::item)
                    .collect(),
                _ => vec![],
            };
            self.json(items)
        })
    }

    fn aura_rows(&self, auras: Option<&Auras>) -> Result<Option<String>> {
        self.json(
            active(auras, self.session.now())
                .map(rows::aura)
                .collect::<Vec<_>>(),
        )
    }

    fn monster_auras(&self, monster: Option<&Monster>) -> Result<Option<String>> {
        match monster {
            Some(m) => self.aura_rows(Some(&m.auras)),
            None => Ok(Some(NO_MONSTER.into())),
        }
    }
}

impl SkuaBackend for ProtocolBackend<'_> {
    fn is_logged_in(&self) -> Result<Option<String>> {
        self.json(AuthBackend::is_logged_in(self)?)
    }

    fn is_kicked(&self) -> Result<Option<String>> {
        self.json(self.is_temporarily_kicked()?)
    }

    fn is_player_loaded(&self) -> Result<bool> {
        Ok(self.session.readiness() == Readiness::Ready && self.read(|w| bag(w).next().is_some()))
    }

    fn map_loaded(&self) -> Result<bool> {
        Ok(matches!(
            self.session.readiness(),
            Readiness::Offline | Readiness::Ready
        ))
    }

    fn map_title(&self) -> Result<Option<String>> {
        if self.session.readiness() != Readiness::Ready {
            return Ok(None);
        }
        Ok(self.read(|w| {
            let n = w.room.players.len();
            let suffix = if n > 1 { "(s)" } else { "" };
            Some(format!("{n} player{suffix} in {}", w.room.name))
        }))
    }

    fn walk_to(&self, x: i32, y: i32, speed: i32) -> Result<()> {
        PlayerBackend::walk_to(self, x, y, if speed == 8 { 0. } else { f64::from(speed) })?;
        Ok(())
    }

    fn jump_correct_room(
        &self,
        cell: String,
        pad: String,
        _: bool,
        client_only: bool,
    ) -> Result<()> {
        if client_only {
            self.jump_local(cell, pad)
        } else {
            self.jump(cell, pad)
        }
    }

    fn disable_death_ad(&self, _: bool) -> Result<()> {
        Ok(())
    }

    fn send_client_packet(&self, packet: String, kind: String) -> Result<()> {
        self.send_to_client(packet, kind)
    }

    fn untarget_self(&self) -> Result<()> {
        if self.read(targeting_self) {
            self.cancel_target()?;
        }
        Ok(())
    }

    fn attack_player(&self, name: String) -> Result<Option<String>> {
        let id = self.read(|w| w.room.players.get(&name.to_ascii_lowercase())?.uid);
        if let Some(id) = id {
            self.engage(Target::Player(id))?;
        }
        self.json(id.is_some())
    }

    fn has_target(&self) -> Result<bool> {
        let (selected, valid) = self.read(|w| (w.target.is_some(), has_target(w)));
        if selected && !valid {
            self.cancel_target()?;
        }
        Ok(valid)
    }

    fn get_target_monster(&self) -> Result<Option<String>> {
        let (valid, row) = self.read(|w| {
            let valid = has_target(w);
            let row = match w.target {
                Some(Target::Monster(id)) if valid => w
                    .room
                    .monsters
                    .get(&id)
                    .and_then(|m| rows::monster(w, id, m))
                    .map(|m| self.json(m)),
                _ => None,
            };
            (w.target.is_none() || valid, row)
        });
        if !valid {
            self.cancel_target()?;
        }
        row.unwrap_or_else(|| Ok(Some("{}".into())))
    }

    fn monster_death(&self) -> Result<bool> {
        let (dead, cancel) = self.read(|w| {
            let cancel = w.target.is_some() && (targeting_self(w) || !has_target(w));
            (!playing(w) || w.target.is_none() || cancel, cancel)
        });
        if cancel {
            self.cancel_target()?;
        }
        Ok(dead)
    }

    fn available_monsters(&self) -> Result<Option<String>> {
        self.monster_rows(|cell, here| cell == here)
    }

    fn current_monsters(&self) -> Result<Option<String>> {
        self.monster_rows(str::eq_ignore_ascii_case)
    }

    fn get_monsters(&self) -> Result<Option<String>> {
        self.monster_rows(|_, _| true)
    }

    fn cell_players(&self) -> Result<Option<String>> {
        self.read(|w| {
            let Some(me) = w.me() else {
                return Ok(Some("null".into()));
            };
            self.json(
                w.room
                    .players
                    .values()
                    .filter(|p| p.cell == me.cell)
                    .map(|p| rows::player(w, p))
                    .collect::<Vec<_>>(),
            )
        })
    }

    fn can_use_skill(&self, index: i32, ignore_target: bool) -> Result<Option<String>> {
        self.json(self.skill_ready(index, ignore_target))
    }

    fn global_cooldown_remaining(&self) -> Result<Option<String>> {
        self.json(self.read(|w| cooldown(w, self.session.now())))
    }

    fn skill_turn(&self, ignore_target: bool) -> Result<Value> {
        Ok(self.read(|w| {
            let alive = playing(w);
            if !alive
                || (!ignore_target && !has_target(w))
                || self.session.readiness() != Readiness::Ready
                || bag(w).next().is_none()
            {
                return object([field("alive", alive), field("ready", false)]);
            }
            object([
                field("alive", alive),
                field("ready", true),
                field("cooldown", cooldown(w, self.session.now())),
                field("rank", w.me().map_or(0, |p| rank(p.class_points))),
            ])
        }))
    }

    fn active_quests(&self) -> Result<Option<String>> {
        self.quest_rows(false)
    }

    fn completed_quests(&self) -> Result<Option<String>> {
        self.quest_rows(true)
    }

    fn quest_ready(&self, quest_id: i32, in_progress: bool) -> Result<bool> {
        Ok(self.read(|w| {
            !playing(w) || w.accepted_quests.contains(&QuestId(quest_id.into())) == in_progress
        }))
    }

    fn quest_range_ready(&self, start: i32, end: i32, initial: f64) -> Result<Value> {
        Ok(Value::Bool(self.read(|w| {
            !playing(w)
                || w.quests.len() as f64 > initial
                || w.quests
                    .keys()
                    .any(|id| (i64::from(start)..=i64::from(end)).contains(&id.0))
        })))
    }

    fn rest_ready(&self) -> Result<Value> {
        Ok(Value::Bool(self.read(|w| {
            !playing(w)
                || w.me().is_some_and(|p| {
                    let v = p.vitals;
                    v.hp.unwrap_or_default() >= v.max_hp.unwrap_or_default()
                        && v.mp.unwrap_or_default() >= v.max_mp.unwrap_or_default()
                })
        })))
    }

    fn monster_spawn_ready(&self, query: Value) -> Result<Value> {
        Ok(Value::Bool(self.read(|w| {
            let Some(me) = w.me() else {
                return true;
            };
            !playing(w)
                || w.room.monsters.iter().any(|(id, m)| {
                    if me.cell != m.cell {
                        return false;
                    }
                    let Some(def) = definition(w, m) else {
                        return false;
                    };
                    match &query {
                        Value::Null | Value::Undefined => true,
                        Value::String(name) => same_name(&def.name, name),
                        Value::Number(n) => {
                            *n == id.0 as f64 || m.mon_id.is_some_and(|mon| *n == mon.0 as f64)
                        }
                        _ => false,
                    }
                })
        })))
    }

    fn drop_ready(&self, query: Value, present: bool) -> Result<bool> {
        Ok(self.read(|w| {
            !playing(w)
                || w.inventory.drops.iter().any(|i| {
                    i.qty > 0
                        && match &query {
                            Value::String(name) => name == "*" || same_name(name, &i.name),
                            Value::Number(id) => *id == i.id.0 as f64,
                            _ => false,
                        }
                }) == present
        }))
    }

    fn reject_except(&self, whitelist: String) -> Result<Option<String>> {
        let keep = whitelist
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .collect::<std::collections::HashSet<_>>();
        let reject = self.read(|w| {
            w.inventory
                .drops
                .iter()
                .filter(|i| !keep.contains(&i.name.to_lowercase()))
                .map(|i| i.id)
                .collect::<Vec<_>>()
        });
        if !reject.is_empty() {
            let link = self.connection()?;
            for id in reject {
                link.handle.reject_drop(id).map_err(|e| self.error(e))?;
            }
        }
        self.json(true)
    }

    fn has_inventory_categories(&self) -> Result<Option<String>> {
        self.json(true)
    }

    fn inventory_bag_used_slots(&self) -> Result<i32> {
        Ok(self.read(|w| used(w, "bag")))
    }

    fn inventory_misc_used_slots(&self) -> Result<i32> {
        Ok(self.read(|w| used(w, "misc")))
    }

    fn inventory_misc_slots(&self) -> Result<i32> {
        Ok(self.read(|w| w.inventory.bag_slots as i32))
    }

    fn free_slots(&self, kind: String) -> Result<i32> {
        Ok(self.read(|w| {
            let inv = &w.inventory;
            match kind.as_str() {
                "bag" | "misc" => inv.bag_slots as i32 - used(w, &kind),
                "house" => inv.house_slots as i32 - house(w).count() as i32,
                "bank" => inv.bank_slots as i32 - inv.bank_count as i32,
                _ => 0,
            }
        }))
    }

    fn is_favorite_item(&self, _: i32) -> Result<Option<String>> {
        self.json(false)
    }

    fn inventory_pool(&self, item_json: String) -> Result<Option<String>> {
        let query: ItemQuery = serde_json::from_str(&item_json).map_err(|e| self.error(e))?;
        Ok(Some(query.pool().as_str().into()))
    }

    fn inventory_has_space_for(
        &self,
        item_json: String,
        quantity: i32,
        purchase: bool,
        outgoing_json: Option<String>,
    ) -> Result<Option<String>> {
        let parse = |s: &str| serde_json::from_str::<ItemQuery>(s).map_err(|e| self.error(e));
        let item = parse(&item_json)?;
        let outgoing = outgoing_json
            .as_deref()
            .map(parse)
            .transpose()?
            .and_then(|q| q.id);
        self.json(self.read(|w| item.fits(w, quantity.max(1) as u32, purchase, outgoing)))
    }

    fn get_unmet_purchase_requirements(
        &self,
        item_id: i32,
        shop_item_id: i32,
        quantity: i32,
    ) -> Result<Option<String>> {
        let shop_item = (shop_item_id != -1).then_some(ShopItemId(shop_item_id.into()));
        self.read(|w| match listing(w, ItemId(item_id.into()), shop_item) {
            Some(row) => self.json(unmet(w, row, quantity)),
            None => self.json(["Item is not in the loaded shop."]),
        })
    }

    fn current_class_candidates(&self) -> Result<Option<String>> {
        self.read(|w| {
            if !playing(w) {
                return Ok(None);
            }
            let items = bag(w)
                .filter(|i| i.equipped && i.pool() == InvCat::Class)
                .map(rows::item)
                .collect::<Vec<_>>();
            if items.is_empty() {
                Ok(None)
            } else {
                self.json(items)
            }
        })
    }

    fn has_item(&self, name: String, quantity: i32, temporary: bool) -> Result<bool> {
        let matches = |i: &Item| {
            same_name(&i.name, &name)
                && (i.qty >= quantity.max(0) as u32 || i.kind.trim().eq_ignore_ascii_case("class"))
        };
        Ok(self.read(|w| {
            if temporary {
                w.inventory.temp.iter().any(matches)
            } else {
                bag(w).any(matches)
            }
        }))
    }

    fn house_item_stacks(&self, name: String) -> Result<Option<String>> {
        self.read(|w| {
            self.json(
                house(w)
                    .filter(|i| same_name(&i.name, &name))
                    .map(|i| rows::Stack {
                        i_qty: i.qty,
                        s_type: &i.kind,
                    })
                    .collect::<Vec<_>>(),
            )
        })
    }

    fn find_items_by_name(&self, path: String, name: String) -> Result<Option<String>> {
        let wanted = name.to_lowercase();
        self.matching_items(&path, |i| {
            if !i.name.is_ascii() {
                return i.name.to_lowercase().contains(&wanted);
            }
            wanted.is_empty()
                || i.name
                    .as_bytes()
                    .windows(wanted.len())
                    .any(|part| part.eq_ignore_ascii_case(wanted.as_bytes()))
        })
    }

    fn find_items_by_id(&self, path: String, id: i32) -> Result<Option<String>> {
        self.matching_items(&path, |i| i.id.0 == i64::from(id))
    }

    fn find_added_item(&self, id: i32) -> Result<Option<String>> {
        self.read(|w| {
            let matches = |i: &&Item| i.id.0 == i64::from(id);
            let mut items = bag(w).filter(matches).map(rows::item).collect::<Vec<_>>();
            let mut key = "inventory";
            if items.is_empty() {
                items.extend(w.inventory.temp.iter().filter(matches).map(rows::item));
                key = "temporary";
            }
            if items.is_empty() {
                items.extend(w.inventory.bank.iter().filter(matches).map(rows::item));
                key = "bank";
            }
            self.json(BTreeMap::from([(key, items)]))
        })
    }

    fn self_auras(&self) -> Result<Option<String>> {
        self.read(|w| self.aura_rows(w.me().map(|p| &p.auras)))
    }

    fn target_auras(&self) -> Result<Option<String>> {
        self.read(|w| self.aura_rows(has_target(w).then(|| applied(w, "Target")).flatten()))
    }

    fn get_player_aura(&self, name: String) -> Result<Option<String>> {
        self.read(|w| {
            self.aura_rows(
                w.room
                    .players
                    .get(&name.to_ascii_lowercase())
                    .map(|p| &p.auras),
            )
        })
    }

    fn has_active_aura(&self, subject: String, names: Value) -> Result<bool> {
        let Value::List(names) = names else {
            return Ok(false);
        };
        Ok(self.read(|w| {
            if subject != "Self" && !has_target(w) {
                return false;
            }
            active(applied(w, &subject), self.session.now()).any(|a| {
                names
                    .iter()
                    .any(|n| matches!(n, Value::String(s) if same_name(s, a.name.as_str())))
            })
        }))
    }

    fn has_any_active_aura(&self, subject: String, names: String) -> Result<Option<String>> {
        self.json(self.read(|w| {
            active(applied(w, &subject), self.session.now())
                .any(|a| names.split(',').any(|n| same_name(n, a.name.as_str())))
        }))
    }

    fn get_aura_stacks(&self, subject: String, name: String) -> Result<i32> {
        Ok(self.read(|w| {
            active(subject_auras(w, &subject), self.session.now())
                .find(|a| same_name(a.name.as_str(), &name))
                .map_or(0, |a| a.stacks() as i32)
        }))
    }

    fn get_aura_snapshots(&self, subject: String) -> Result<Option<String>> {
        self.read(|w| {
            let now = self.session.now();
            let rows = subject_auras(w, &subject)
                .into_iter()
                .flat_map(|a| a.hud(now))
                .enumerate()
                .map(rows::snapshot);
            self.json(rows.collect::<Vec<_>>())
        })
    }

    fn get_aura_rule_stacks(&self, subject: String, name: String) -> Result<Option<String>> {
        let n = self.read(|w| {
            let mut sum = 0.;
            let mut stacks = 0;
            for aura in active(subject_auras(w, &subject), self.session.now())
                .filter(|a| same_name(a.name.as_str(), &name))
            {
                sum += aura.value.unwrap_or(1.);
                stacks = stacks.max(aura.stacks());
            }
            f64::from(stacks).max(sum)
        });
        Ok(Some(n.to_string()))
    }

    fn get_auras_value(&self, subject: String, name: String) -> Result<f64> {
        Ok(self.read(|w| {
            let Some(auras) = applied(w, &subject) else {
                return 442.;
            };
            active(Some(auras), self.session.now())
                .find(|a| same_name(a.name.as_str(), &name))
                .map_or(444., |a| a.value.unwrap_or(1.))
        }))
    }

    fn get_monster_aura_by_name(&self, name: String) -> Result<Option<String>> {
        self.read(|w| {
            self.monster_auras(
                w.room
                    .monsters
                    .values()
                    .rev()
                    .find(|m| definition(w, m).is_some_and(|d| same_name(&d.name, &name))),
            )
        })
    }

    fn get_monster_aura_by_id(&self, id: i32) -> Result<Option<String>> {
        self.read(|w| self.monster_auras(w.room.monsters.get(&MonMapId(id.into()))))
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "these tests verify the complete lists returned to scripts"
)]
mod tests {
    use crate::{
        bridge::{self, Value, skua, to_json},
        lite::{Result, testing::Game},
    };
    use serde_json::{Value as Json, json};

    fn decode(reply: Result<Option<String>>) -> Json {
        serde_json::from_str(&reply.unwrap().unwrap()).unwrap()
    }

    const ARENA: &str = r#""cmd":"moveToArea","areaId":42,"areaName":"arena-1",
        "uoBranch":[{"strUsername":"Aster","entID":101,"intState":1,"intHP":800,"intHPMax":900,
            "intMP":100,"intMPMax":100,"strFrame":"Enter"}],
        "mondef":[{"MonID":8,"strMonName":"Wolf","intHPMax":400,"strMonFileName":"wolf.swf"}],
        "monmap":[
            {"MonID":8,"MonMapID":3,"strFrame":"Enter","intState":1,"intHP":250},
            {"MonID":8,"MonMapID":4,"strFrame":"Enter","intState":0,"intHP":0},
            {"MonID":8,"MonMapID":5,"strFrame":"enter","intState":0,"intHP":0},
            {"MonID":8,"MonMapID":6,"strFrame":"Hall","intState":1,"intHP":300}
        ]"#;

    #[tokio::test]
    async fn approaching_the_selected_target_starts_auto_attack() {
        let game = Game::new().await;
        let mut peer = game.ready("[]").await;
        game.inject(ARENA).await;
        game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"aa","tgt":"h","cd":2000}]}"#)
            .await;
        let b = &game.bridge;
        bridge::flash::call_game_function(
            b,
            "sfc.sendString",
            vec!["%xt%zm%gar%1%0%a1>m:3%wvz%".into()],
        )
        .unwrap();
        peer.expect("%xt%zm%gar%1%0%a1>m:3%wvz%").await;
        assert_eq!(
            decode(bridge::flash::call_game_function0(
                b,
                "world.approachTarget"
            )),
            Json::Null
        );
        peer.expect("%xt%zm%gar%1%1%aa>m:3%wvz%").await;
    }

    #[tokio::test]
    async fn dead_monsters_count_for_spawns_but_cannot_keep_a_skill_turn_ready() {
        let game = Game::new().await;
        let _peer = game
            .ready(r#"[{"ItemID":1,"sType":"Class","bEquip":1}]"#)
            .await;
        game.inject(ARENA).await;
        game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"a1","tgt":"h","cd":4000}]}"#)
            .await;
        let b = &game.bridge;
        let available = decode(skua::available_monsters(b));
        assert_eq!(available.as_array().unwrap().len(), 2);
        assert_eq!(available[1]["intHP"], 0);
        assert_eq!(available[1]["intHPMax"], 400);
        assert_eq!(
            decode(skua::current_monsters(b)).as_array().unwrap().len(),
            3
        );
        assert_eq!(decode(skua::get_monsters(b)).as_array().unwrap().len(), 4);
        for query in [Value::Null, "wOlF".into(), 8.into(), 4.into()] {
            assert_eq!(skua::monster_spawn_ready(b, query), Ok(Value::Bool(true)));
        }
        assert_eq!(
            skua::monster_spawn_ready(b, 5.into()),
            Ok(Value::Bool(false))
        );
        assert_eq!(skua::rest_ready(b), Ok(Value::Bool(false)));
        let turn = || to_json(skua::skill_turn(b, false).unwrap());
        assert_eq!(turn(), json!({"alive":true,"ready":false}));
        assert_eq!(decode(skua::can_use_skill(b, 1, None)), false);
        assert_eq!(decode(skua::can_use_skill(b, 1, Some(true))), true);
        assert!(
            bridge::combat::attack_monster(b, bridge::from_json(json!({"monsterMapId":3})))
                .unwrap()
        );
        assert_eq!(
            turn(),
            json!({"alive":true,"ready":true,"cooldown":0.0,"rank":1.0})
        );
        assert_eq!(decode(skua::get_target_monster(b))["MonMapID"], 3);
        game.inject(r#""cmd":"ct","m":{"3":{"intState":0,"intHP":0}}"#)
            .await;
        assert_eq!(decode(skua::get_target_monster(b)), json!({}));
        assert!(skua::monster_death(b).unwrap());
        assert_eq!(decode(skua::attack_player(b, "ASTER")), true);
        assert!(skua::has_target(b).unwrap());
        assert!(skua::monster_death(b).unwrap());
        assert!(!skua::has_target(b).unwrap());
    }

    #[tokio::test]
    async fn active_auras_distinguish_stacks_values_and_seconds_remaining() {
        let game = Game::new().await;
        let _peer = game.ready("[]").await;
        game.inject(ARENA).await;
        let b = &game.bridge;
        let stacks = || {
            skua::get_aura_rule_stacks(b, "Self", "guard")
                .unwrap()
                .unwrap()
        };
        assert_eq!(skua::get_auras_value(b, "Target", "Guard"), Ok(442.));
        assert_eq!(skua::get_auras_value(b, "Self", "Guard"), Ok(444.));
        game.inject(
            r#""cmd":"ct","a":[
            {"cmd":"aura+","tInf":"p:101","aura":{"nam":"Guard","stk":5,"val":3,"dur":3,"t":"s"}},
            {"cmd":"aura+","tInf":"m:6","aura":{"nam":"Last"}}]"#,
        )
        .await;
        assert_eq!(stacks(), "5");
        assert!(skua::has_active_aura(b, "Self", Value::List(vec!["guard".into()])).unwrap());
        assert_eq!(
            decode(skua::get_monster_aura_by_name(b, "wolf"))[0]["nam"],
            "Last"
        );
        assert_eq!(
            skua::get_monster_aura_by_id(b, 99).unwrap().unwrap(),
            "Error: Couldn't get Monster Object Tree"
        );
        game.clock.advance(1250);
        let snapshot = decode(skua::get_aura_snapshots(b, "Self"));
        assert_eq!(snapshot[0]["remaining"], 1.75);
        assert_eq!(snapshot[0]["n"], 5);
        assert_eq!(decode(skua::self_auras(b))[0]["ts"], 100000);
        game.inject(
            r#""cmd":"ct","a":[{"cmd":"aura++","tInf":"p:101","aura":{
            "nam":"Guard","stk":5,"val":7,"dur":1,"t":"s"}}]"#,
        )
        .await;
        assert_eq!(stacks(), "7");
        assert_eq!(skua::get_aura_stacks(b, "Self", "Guard"), Ok(5));
        game.clock.advance(1000);
        assert_eq!(stacks(), "0");
        assert_eq!(decode(skua::self_auras(b)), json!([]));
    }

    #[tokio::test]
    async fn retained_stacks_occupy_a_slot_before_and_after_drop_details_arrive() {
        let game = Game::new().await;
        let _peer = game
            .ready(r#"[{"ItemID":45739,"sType":"Resource","iQty":0},{"ItemID":2,"sType":"Note"}]"#)
            .await;
        game.inject(
            r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iBagSlots":2}"#,
        )
        .await;
        let fits = |outgoing| {
            decode(skua::inventory_has_space_for(
                &game.bridge,
                r#"{"ItemID":7,"sType":"Note"}"#,
                None,
                None,
                Some(outgoing),
            ))
        };
        assert_eq!(fits(r#"{"ItemID":45739}"#), false);
        assert_eq!(fits(r#"{"ItemID":2}"#), true);
        game.inject(r#""cmd":"dropItem","items":[{"ItemID":7,"sType":"Note"}]"#)
            .await;
        assert_eq!(fits(r#"{"ItemID":45739}"#), false);
        assert_eq!(fits(r#"{"ItemID":2}"#), true);
    }

    #[tokio::test]
    async fn numeric_item_metadata_uses_the_bag_in_inventory_and_partial_queries() {
        let game = Game::new().await;
        let _peer = game
            .ready(r#"[{"ItemID":1,"sType":"Item","sMeta":12}]"#)
            .await;
        let b = &game.bridge;
        let item = bridge::inventory::get_item(b, bridge::from_json(json!({"itemId":1}))).unwrap();
        assert_eq!(to_json(item)["pool"], "bag");
        let pool = |query| skua::inventory_pool(b, query).unwrap().unwrap();
        assert_eq!(pool(r#"{"sType":"Item","sMeta":12}"#), "bag");
        assert_eq!(
            pool(r#"{"sType":"Item","sMeta":" 12 ","bHouse":"0"}"#),
            "bag"
        );
    }

    #[tokio::test]
    async fn a_bank_swap_only_frees_space_in_the_outgoing_pool() {
        let game = Game::new().await;
        let mut peer = game
            .ready(r#"[{"ItemID":1,"CharItemID":11,"sType":"Sword"},{"ItemID":2,"sType":"Note"}]"#)
            .await;
        game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iBagSlots":1,"CharID":201}"#).await;
        let b = &game.bridge;
        bridge::bank::load_items(b).unwrap();
        game.serve(game.server.http.reply(
            mira_protocol::testing::BANK,
            200,
            r#"[{"ItemID":3,"CharItemID":13,"sType":"Cape"}]"#,
        ))
        .await;
        game.until(|| bridge::bank::is_loaded(b).unwrap()).await;
        let fits = |outgoing| {
            decode(skua::inventory_has_space_for(
                b,
                r#"{"ItemID":3}"#,
                None,
                None,
                outgoing,
            ))
        };
        assert_eq!(fits(None), false);
        assert_eq!(fits(Some(r#"{"ItemID":"1"}"#)), true);
        assert_eq!(fits(Some(r#"{"ItemID":2}"#)), false);
        let item = |id| bridge::from_json(json!({"itemId":id}));
        assert!(bridge::bank::swap(b, item(1), item(3)).unwrap());
        peer.expect("%xt%zm%bankSwapInv%42%1%11%3%13%").await;
        game.inject(r#""cmd":"bankSwapInv","invItemID":1,"bankItemID":3"#)
            .await;
        let ids = |path| {
            let rows = decode(bridge::flash::get_game_object(b, path));
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row["ItemID"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("world.myAvatar.items"), [2, 3]);
        assert_eq!(ids("world.bankinfo.items"), [1]);
        game.inject(r#""cmd":"addItems","items":[{"ItemID":4,"sType":"Helm","bTemp":0}]"#)
            .await;
        assert_eq!(skua::free_slots(b, "bag"), Ok(-1));
        assert_eq!(skua::free_slots(b, "misc"), Ok(0));
    }

    #[tokio::test]
    async fn shop_requirements_combine_materials_and_token_costs_per_bundle() {
        let game = Game::new().await;
        let _peer = game.ready(r#"[{"ItemID":2,"sName":"Ore","iQty":4}]"#).await;
        game.inject(
            r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[
            {"ShopItemID":1,"ItemID":3,"iQty":2,"iQSindex":7,"iQSvalue":2,"TokID":2,"TokQty":1,
            "turnin":[{"ItemID":2,"iQty":2},{"ItemID":9,"iQty":1}]}]}"#,
        )
        .await;
        let missing = |id, qty| {
            decode(skua::get_unmet_purchase_requirements(
                &game.bridge,
                3,
                id,
                qty,
            ))
        };
        assert_eq!(missing(4, None), json!(["Item is not in the loaded shop."]));
        assert_eq!(
            missing(1, Some(0)),
            json!(["Purchase quantity must be positive."])
        );
        assert_eq!(
            missing(-1, Some(4)),
            json!([
                "Quest requirement not met.",
                "Missing 2 x Ore in inventory.",
                "Missing 2 x Item #9 in inventory."
            ])
        );
    }

    #[tokio::test]
    async fn waits_observe_quest_progress_and_only_kept_drops() {
        let game = Game::new().await;
        let _peer = game.ready("[]").await;
        game.inject(ARENA).await;
        let b = &game.bridge;
        game.inject(
            r#""cmd":"getQuests","quests":[{"QuestID":12,"turnin":[{"ItemID":55,"iQty":1}]}]"#,
        )
        .await;
        game.inject(r#""cmd":"acceptQuest","bSuccess":1,"QuestID":12"#)
            .await;
        assert_eq!(
            skua::quest_range_ready(b, 11, 13, 1.),
            Ok(Value::Bool(true))
        );
        assert_eq!(skua::quest_range_ready(b, 1, 3, 1.), Ok(Value::Bool(false)));
        assert_eq!(skua::quest_range_ready(b, 1, 3, 0.), Ok(Value::Bool(true)));
        assert!(skua::quest_ready(b, 12, true).unwrap());
        assert_eq!(decode(skua::active_quests(b))[0]["status"], "p");
        assert_eq!(decode(skua::completed_quests(b)), json!([]));
        game.inject(
            r#""cmd":"dropItem","items":[{"ItemID":55,"sName":"Gem"},{"ItemID":56,"sName":"Ore"}]"#,
        )
        .await;
        assert!(skua::drop_ready(b, "*".into(), true).unwrap());
        assert!(skua::drop_ready(b, 56.into(), true).unwrap());
        assert_eq!(decode(skua::reject_except(b, "gem")), true);
        assert!(skua::drop_ready(b, "Gem".into(), true).unwrap());
        assert!(skua::drop_ready(b, 56.into(), false).unwrap());
        assert!(skua::drop_ready(b, Value::Null, false).unwrap());
        game.inject(r#""cmd":"addItems","items":[{"ItemID":55,"sName":"Gem","iQty":1}]"#)
            .await;
        assert_eq!(decode(skua::completed_quests(b))[0]["status"], "c");
    }
}
