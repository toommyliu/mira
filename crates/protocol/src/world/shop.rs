use std::collections::BTreeMap;

use serde_json::Value;

use super::{Checked, Enhancement, Events, Fields, Item, World, WorldEvent, rows};
use crate::{FactionId, ItemId, ShopId, ShopItemId, encode, flex};

#[derive(Debug)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub items: Vec<Listing>,
    pub field: String,
    pub index: i32,
    pub limited: bool,
    pub house: bool,
    pub merge: bool,
}

#[derive(Debug)]
pub struct Material {
    pub id: ItemId,
    pub name: String,
    pub qty: u32,
}

#[derive(Debug)]
pub struct Listing {
    pub id: ShopItemId,
    pub item: Item,
    pub remaining: i32,
    pub staff: bool,
    pub required_quest: String,
    pub required_quests: String,
    pub faction: Option<FactionId>,
    pub faction_name: String,
    pub required_rep: u32,
    pub class: Option<ItemId>,
    pub required_cp: u32,
    pub pattern: Option<u32>,
    pub proc_id: Option<u32>,
    pub turn_in: Vec<Material>,
    pub token: Option<Material>,
}

impl Listing {
    pub fn requirements(&self, qty: u32) -> BTreeMap<ItemId, u32> {
        let bundles = (qty / self.item.qty.max(1)).max(1);
        let mut needs = BTreeMap::<ItemId, u32>::new();
        for material in self.turn_in.iter().chain(&self.token) {
            let count = needs.entry(material.id).or_default();
            *count = count.saturating_add(material.qty.saturating_mul(bundles));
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
            turn_in.push(Material {
                id: Item::id(material, key)?,
                name: material.text("sName").into(),
                qty: material.required("iQty")?,
            });
            Ok(())
        });
        let token = match (row.num("TokID")?, row.num("TokQty")?) {
            (Some(id), Some(qty)) if id > 0 && qty > 0 => Some(Material {
                id: ItemId(id),
                name: row.text("TokName").into(),
                qty,
            }),
            _ => None,
        };
        Ok(Self {
            id: ShopItemId(row.required("ShopItemID")?),
            item: Item::read(row, None)?,
            remaining: row.num("iQtyRemain")?.unwrap_or(-1),
            staff: row.flag("bStaff")?.unwrap_or(false),
            required_quest: row.text("sQuest").into(),
            required_quests: row.text("sReqQuests").into(),
            faction: row.num("FactionID")?.filter(|&id| id > 1).map(FactionId),
            faction_name: row.text("sFaction").into(),
            required_rep: row.num("iReqRep")?.unwrap_or(0),
            class: row.num("iClass")?.filter(|&id| id > 0).map(ItemId),
            required_cp: row.num("iReqCP")?.unwrap_or(0),
            pattern: row.num("PatternID")?,
            proc_id: row.num("ItemProcID")?,
            turn_in,
            token,
        })
    }
}

impl World {
    pub fn purchase_pending(&self, now_ms: i64) -> bool {
        self.pending_purchases.iter().any(|p| p.active(now_ms))
    }

    pub(super) fn allow_purchase_retry(&mut self) {
        for purchase in &mut self.pending_purchases {
            purchase.sent_ms = i64::MIN;
        }
    }

    pub(super) fn shop_update(
        &mut self,
        cmd: &str,
        data: &Value,
        now_ms: i64,
        out: &mut Events,
    ) -> Checked {
        match cmd {
            "loadShop" => {
                let info = &data["shopinfo"];
                let id = ShopId(info.required("ShopID")?);
                let mut items = Vec::new();
                let mut merge = false;
                rows(info, "items", out, |_, row, out| {
                    merge |= row.get("turnin").is_some();
                    items.push(Listing::read(row, out)?);
                    Ok(())
                });
                self.shop = Some(Shop {
                    id,
                    name: info.text("sName").into(),
                    field: info.text("sField").into(),
                    index: info.num("iIndex")?.unwrap_or(-1),
                    limited: info.flag("bLimited")?.unwrap_or(false),
                    house: info.flag("bHouse")?.unwrap_or(false),
                    merge,
                    items,
                });
            }
            "loadHairShop" => self.hair_shop = Some(ShopId(data.required("HairShopID")?)),
            "buyItem" => {
                let reply_id = data.num::<i64>("ItemID")?;
                let Some(index) = self
                    .pending_purchases
                    .iter()
                    .position(|p| reply_id.is_none_or(|id| p.item.id.0 == id))
                else {
                    return Ok(());
                };
                if data.flag("bitSuccess")? != Some(true) {
                    if reply_id.is_none() {
                        self.allow_purchase_retry();
                    } else {
                        self.pending_purchases.remove(index);
                    }
                    return Ok(());
                }
                let mut item = self.pending_purchases.remove(index).unwrap().item;
                let id = item.id;
                let qty = data.required::<u32>("iQty")?;
                let price = item.cost.saturating_mul(u64::from(qty));
                let funds = if item.coins {
                    item.purchase_hours = Some(0.0);
                    item.purchased_at_ms = Some(now_ms);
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
