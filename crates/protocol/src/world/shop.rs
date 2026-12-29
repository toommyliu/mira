use std::collections::BTreeMap;

use serde_json::Value;

use super::{Checked, Enhancement, Events, Fields, Item, World, WorldEvent, rows};
use crate::{ItemId, ShopId, ShopItemId, encode, flex};

#[derive(Debug)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub items: Vec<Listing>,
}

#[derive(Debug)]
pub struct Listing {
    pub id: ShopItemId,
    pub item: Item,
    pub remaining: i32,
    pub turn_in: Vec<(ItemId, u32)>,
    pub token: Option<(ItemId, u32)>,
}

impl Listing {
    pub fn requirements(&self, qty: u32) -> BTreeMap<ItemId, u32> {
        let bundles = (qty / self.item.qty.max(1)).max(1);
        let mut needs = BTreeMap::<ItemId, u32>::new();
        for &(id, cost) in self.turn_in.iter().chain(self.token.iter()) {
            let count = needs.entry(id).or_default();
            *count = count.saturating_add(cost.saturating_mul(bundles));
        }
        needs
    }

    pub fn purchase(&self, shop: ShopId) -> encode::Listing {
        encode::Listing {
            item: self.item.id,
            shop,
            shop_item: self.id,
            bundle: self.item.qty.max(1),
            is_class: self.item.slot == "ar",
        }
    }

    fn read(row: &Value, out: &mut Events) -> Checked<Self> {
        let mut turn_in = Vec::new();
        rows(row, "turnin", out, |key, material, _| {
            turn_in.push((Item::id(material, key)?, material.required("iQty")?));
            Ok(())
        });
        let token = match (row.num("TokID")?, row.num("TokQty")?) {
            (Some(id), Some(qty)) if id > 0 && qty > 0 => Some((ItemId(id), qty)),
            _ => None,
        };
        Ok(Self {
            id: ShopItemId(row.required("ShopItemID")?),
            item: Item::read(row, None)?,
            remaining: row.num("iQtyRemain")?.unwrap_or(-1),
            turn_in,
            token,
        })
    }
}

impl World {
    pub(super) fn shop_update(&mut self, cmd: &str, data: &Value, out: &mut Events) -> Checked {
        match cmd {
            "loadShop" => {
                let info = &data["shopinfo"];
                let id = ShopId(info.required("ShopID")?);
                let mut items = Vec::new();
                rows(info, "items", out, |_, row, out| {
                    items.push(Listing::read(row, out)?);
                    Ok(())
                });
                self.shop = Some(Shop {
                    id,
                    name: info.text("sName").into(),
                    items,
                });
            }
            "loadHairShop" => self.hair_shop = Some(ShopId(data.required("HairShopID")?)),
            "buyItem" => {
                let reply_id = data.num::<i64>("ItemID")?;
                let Some(pending) = &mut self.pending_purchase else {
                    return Ok(());
                };
                if reply_id.is_some_and(|id| id != pending.item.id.0) {
                    return Ok(());
                }
                if data.flag("bitSuccess")? != Some(true) {
                    if reply_id.is_none() {
                        pending.sent_ms = i64::MIN;
                    } else {
                        self.pending_purchase = None;
                    }
                    return Ok(());
                }
                let item = self.pending_purchase.take().unwrap().item;
                let id = item.id;
                let qty = data.required::<u32>("iQty")?;
                let price = item.cost.saturating_mul(u64::from(qty));
                let funds = if item.coins {
                    &mut self.coins
                } else {
                    &mut self.gold
                };
                self.inventory.grant(id, data, Some(item))?;
                *funds = funds.saturating_sub(price);
                out.push(WorldEvent::Purchased(id));
            }
            "enhanceItemShop" | "enhanceItemLocal" => {
                if data.flag("bSuccess")? == Some(false) {
                    return Ok(());
                }
                let enhancement = Enhancement::read(data)?.ok_or("EnhID")?;
                let mut enhance = |id| {
                    if let Some(item) = self.inventory.items.iter_mut().find(|i| i.id == id) {
                        item.enhancement = Some(enhancement);
                    }
                };
                if cmd == "enhanceItemLocal" {
                    enhance(ItemId(data.required("ItemID")?));
                } else {
                    let cost = data.num("iCost")?.unwrap_or(0);
                    for id in data["ItemIDs"].as_array().ok_or("ItemIDs")? {
                        if let Ok(id) = flex::int(id) {
                            enhance(ItemId(id));
                        } else {
                            out.push(WorldEvent::Malformed("ItemID"));
                        }
                    }
                    self.gold = self.gold.saturating_sub(cost);
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
