use mira_protocol::{CharItemId, FactionId, ItemId, ShopId, ShopItemId, flex};
use serde::{Deserialize, Deserializer, Serialize};

use crate::enhancement::EnhancementFields;
use crate::faction::Faction;
use crate::inventory::{Inventory, ItemInfo, Pool};
use crate::player::Me;
use crate::quest::Held;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shop {
    #[serde(rename(deserialize = "ShopID"))]
    pub id: ShopId,
    #[serde(rename(deserialize = "sName"), default)]
    pub name: String,
    #[serde(
        rename(deserialize = "bUpgrd"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub member: bool,
    #[serde(
        rename(deserialize = "bLimited"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub limited: bool,
    #[serde(rename(deserialize = "Location"), default, deserialize_with = "maps")]
    pub maps: Vec<String>,
    #[serde(
        rename(deserialize = "bHouse"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub house: bool,
    #[serde(rename(deserialize = "items"), default)]
    pub items: Vec<ShopItem>,
    #[serde(
        rename(deserialize = "iIndex"),
        default,
        deserialize_with = "flex::int"
    )]
    pub index: i64,
    #[serde(
        rename(deserialize = "sField"),
        default,
        deserialize_with = "nullable_string"
    )]
    pub field: String,
    #[serde(
        rename(deserialize = "reqItems"),
        default,
        deserialize_with = "opt_item_id"
    )]
    pub required_item: Option<ItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopItem {
    #[serde(rename(deserialize = "ShopItemID"))]
    pub listing: ShopItemId,
    #[serde(rename(deserialize = "ItemID"))]
    pub id: ItemId,
    #[serde(rename(deserialize = "iQty"), default, deserialize_with = "flex::int")]
    pub qty: u32,
    #[serde(
        rename(deserialize = "FactionID"),
        default,
        deserialize_with = "faction"
    )]
    pub faction: Option<FactionId>,
    #[serde(
        rename(deserialize = "iReqRep"),
        default,
        deserialize_with = "flex::int"
    )]
    pub required_rep: u32,
    #[serde(rename(deserialize = "turnin"), default)]
    pub merge: Vec<MergeCost>,
    #[serde(flatten)]
    pub info: ItemInfo,
    #[serde(flatten, skip_serializing)]
    pub(crate) enhancement: EnhancementFields,
    #[serde(rename(deserialize = "TokID"), default, deserialize_with = "flex::int")]
    pub token: i64,
    #[serde(
        rename(deserialize = "TokQty"),
        default,
        deserialize_with = "flex::int"
    )]
    pub token_qty: u32,
    #[serde(rename(deserialize = "sFaction"), default)]
    pub faction_name: String,
    #[serde(rename(deserialize = "TokName"), default)]
    pub token_name: String,
    #[serde(
        rename(deserialize = "iQtyRemain"),
        default,
        deserialize_with = "flex::opt_int"
    )]
    pub remaining: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeCost {
    #[serde(rename(deserialize = "ItemID"))]
    pub id: ItemId,
    #[serde(rename(deserialize = "sName"), default)]
    pub name: String,
    #[serde(rename(deserialize = "iQty"), default, deserialize_with = "flex::int")]
    pub qty: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurchaseRefusal {
    ShopLocked,
    MembersOnly,
    QuestLocked,
    NeedsReputation,
    SoldOut,
    InsufficientQuantity,
    InventoryFull,
}

const MAX_BUY: u32 = 100_000;

impl Shop {
    pub fn merges(&self) -> bool {
        !self.house && self.items.iter().any(|item| !item.merge.is_empty())
    }

    pub fn locked(&self, me: &Me) -> bool {
        if self.field.is_empty() {
            return false;
        }
        let bit = u32::try_from(self.index).ok();
        bit.and_then(|bit| me.quests.achievement(&self.field, bit)) != Some(true)
    }
}

impl ShopItem {
    pub fn pool(&self) -> Pool {
        self.info.pool()
    }

    fn token(&self) -> Option<(ItemId, u32)> {
        (self.token > 0 && self.token_qty > 0).then_some((ItemId(self.token), self.token_qty))
    }

    pub fn tokens_needed(&self, qty: u32) -> Option<(ItemId, u64)> {
        let (id, per) = self.token()?;
        Some((
            id,
            u64::from(per) * u64::from((qty / self.qty.max(1)).max(1)),
        ))
    }

    pub fn quest_locked(&self, me: &Me) -> bool {
        self.info
            .details
            .quest_slot
            .is_some_and(|slot| me.quests.slot_value(slot) < self.info.details.quest_value)
    }

    pub fn refusal(
        &self,
        shop: &Shop,
        me: &Me,
        held: Held,
        factions: &[Faction],
        qty: u32,
        inventory: &Inventory,
    ) -> Option<PurchaseRefusal> {
        if shop.locked(me) {
            return Some(PurchaseRefusal::ShopLocked);
        }
        if self.info.member && !me.member {
            return Some(PurchaseRefusal::MembersOnly);
        }
        if self.quest_locked(me) {
            return Some(PurchaseRefusal::QuestLocked);
        }
        if let Some(faction_id) = self.faction {
            let rep = factions
                .iter()
                .find(|f| f.id == faction_id)
                .map_or(0, |f| f.rep);
            if rep < self.required_rep {
                return Some(PurchaseRefusal::NeedsReputation);
            }
        }
        if self.remaining == Some(0) {
            return Some(PurchaseRefusal::SoldOut);
        }
        if qty == 0 || self.most_buyable(me, held) < qty {
            return Some(PurchaseRefusal::InsufficientQuantity);
        }
        if inventory.full_for_purchase(self, qty, me) {
            return Some(PurchaseRefusal::InventoryFull);
        }
        None
    }

    pub(crate) fn bundle_costs(&self) -> Vec<(ItemId, u64, bool)> {
        let mut costs: Vec<(ItemId, u64, bool)> = Vec::with_capacity(self.merge.len() + 1);
        for need in &self.merge {
            let qty = u64::from(need.qty.max(1));
            if let Some((_, total, in_merge)) = costs.iter_mut().find(|(id, ..)| *id == need.id) {
                *total = total.saturating_add(qty);
                *in_merge = true;
            } else {
                costs.push((need.id, qty, true));
            }
        }
        if let Some((id, per)) = self.token() {
            let qty = u64::from(per);
            if let Some((_, total, _)) = costs.iter_mut().find(|(existing, ..)| *existing == id) {
                *total = total.saturating_add(qty);
            } else {
                costs.push((id, qty, false));
            }
        }
        costs
    }

    pub fn most_buyable(&self, me: &Me, held: Held) -> u32 {
        let owned = |id: ItemId| held.items.iter().find(|i| i.id == id).map(|i| i.qty);
        let room = if self.info.slot == "ar" {
            u32::from(owned(self.id).is_none())
        } else {
            owned(self.id).map_or(self.info.max_stack, |qty| {
                self.info.max_stack.saturating_sub(qty)
            })
        };
        let mut most = u64::from(room);
        if most < 1 {
            return 0;
        }
        let funds = if self.info.coins { me.coins } else { me.gold };
        if let Some(affordable) = funds.checked_div(self.info.details.cost) {
            most = most.min(affordable);
        }
        let bundle = u64::from(self.qty.max(1));
        for (id, per_bundle, in_merge) in self.bundle_costs() {
            let have = if in_merge { owned(id) } else { held.qty(id) }.unwrap_or(0);
            let sets = u64::from(have) / per_bundle;
            if sets == 0 {
                return 0;
            }
            most = most.min(sets.saturating_mul(bundle));
        }
        most.min(u64::from(MAX_BUY)).min(u64::from(room)) as u32
    }
}

#[derive(Deserialize)]
pub struct Bought {
    #[serde(rename = "bitSuccess", deserialize_with = "flex::bool")]
    pub ok: bool,
    #[serde(rename = "ItemID", default)]
    pub id: Option<ItemId>,
    #[serde(rename = "CharItemID", default)]
    pub char_item_id: Option<CharItemId>,
    #[serde(rename = "iQty", default, deserialize_with = "flex::int")]
    pub qty: u32,
    #[serde(rename = "bBank", default, deserialize_with = "flex::bool")]
    pub bank: bool,
    #[serde(rename = "strMessage", default)]
    pub message: Option<String>,
}

fn maps<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let Some(list) = Option::<String>::deserialize(d)? else {
        return Ok(Vec::new());
    };
    Ok(list
        .split(',')
        .map(str::trim)
        .filter(|map| !map.is_empty())
        .map(str::to_owned)
        .collect())
}

fn nullable_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

fn opt_item_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ItemId>, D::Error> {
    Ok(flex::opt_int::<_, i64>(d)?.filter(|&id| id > 0).map(ItemId))
}

fn faction<'de, D: Deserializer<'de>>(d: D) -> Result<Option<FactionId>, D::Error> {
    let id: i64 = flex::int(d)?;
    Ok((id > 1).then_some(FactionId(id)))
}

#[derive(Deserialize)]
pub struct LoadedShop {
    pub shopinfo: Shop,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::quest::QuestProgress;

    #[test]
    fn shop_tolerates_null_metadata_and_checks_purchase_refusals() {
        let shop: Shop = serde_json::from_value(json!({
            "ShopID": 5, "Location": null, "reqItems": null, "iIndex": "2", "sField": "ia1", "bUpgrd": 1,
            "items": [
                {
                    "ItemID": 9, "ShopItemID": 19, "sName": "Blade", "iCost": 100, "iQty": 1, "iStk": 5,
                    "iQSindex": 2, "iQSvalue": 3, "FactionID": 4, "iReqRep": 500, "bUpg": 1, "iQtyRemain": 8
                },
                {
                    "ItemID": 10, "ShopItemID": 20, "sName": "Free Cape", "iCost": 100, "iQty": 1, "iStk": 1
                }
            ]
        }))
        .unwrap();
        assert!(shop.maps.is_empty());
        assert_eq!(shop.required_item, None);

        let inv = Inventory::default();
        let held = Held {
            items: &inv.items,
            temp: &inv.temp,
        };
        let mut me = Me {
            gold: 500,
            bag_slots: 10,
            ..Me::default()
        };
        let item = &shop.items[0];
        assert_eq!(
            item.refusal(&shop, &me, held, &[], 1, &inv),
            Some(PurchaseRefusal::ShopLocked)
        );

        me.quests = QuestProgress::from_user_data(
            json!({"strQuests": "003", "ia1": 4}).as_object().unwrap(),
        );
        assert_eq!(
            item.refusal(&shop, &me, held, &[], 1, &inv),
            Some(PurchaseRefusal::MembersOnly)
        );
        assert_eq!(shop.items[1].refusal(&shop, &me, held, &[], 1, &inv), None);

        me.member = true;
        assert_eq!(
            item.refusal(&shop, &me, held, &[], 1, &inv),
            Some(PurchaseRefusal::NeedsReputation)
        );

        let faction = Faction {
            id: FactionId(4),
            name: "Good".into(),
            rep: 500,
            rank: 1,
            rank_progress: 500,
            rank_progress_max: Some(900),
        };
        assert_eq!(item.refusal(&shop, &me, held, &[faction], 1, &inv), None);
    }

    #[test]
    fn classes_check_funds_and_overlapping_merge_tokens_combine_costs() {
        let shop: Shop = serde_json::from_value(json!({
            "ShopID": 6,
            "items": [
                {
                    "ItemID": 50, "ShopItemID": 500, "sName": "Paladin", "sES": "ar",
                    "sType": "Class", "iCost": 1000, "iQty": 1, "iStk": 1
                },
                {
                    "ItemID": 60, "ShopItemID": 600, "sName": "Merged Blade", "sES": "Weapon",
                    "iCost": 0, "iQty": 1, "iStk": 1,
                    "TokID": 70, "TokQty": 6,
                    "turnin": [{"ItemID": 70, "iQty": 6}]
                }
            ]
        }))
        .unwrap();
        let inv = Inventory {
            items: std::sync::Arc::new(
                serde_json::from_value(json!([
                    {"ItemID": 70, "CharItemID": 700, "sName": "Token", "iQty": 10, "iStk": 100}
                ]))
                .unwrap(),
            ),
            ..Inventory::default()
        };
        let held = Held {
            items: &inv.items,
            temp: &inv.temp,
        };
        let mut me = Me {
            gold: 0,
            bag_slots: 10,
            ..Me::default()
        };
        assert_eq!(shop.items[0].most_buyable(&me, held), 0);
        assert_eq!(
            shop.items[0].refusal(&shop, &me, held, &[], 1, &inv),
            Some(PurchaseRefusal::InsufficientQuantity)
        );
        me.gold = 1000;
        assert_eq!(shop.items[0].most_buyable(&me, held), 1);
        assert_eq!(shop.items[0].refusal(&shop, &me, held, &[], 1, &inv), None);

        assert_eq!(shop.items[1].most_buyable(&me, held), 0);
        let enough = Inventory {
            items: std::sync::Arc::new(
                serde_json::from_value(json!([
                    {"ItemID": 70, "CharItemID": 700, "sName": "Token", "iQty": 12, "iStk": 100}
                ]))
                .unwrap(),
            ),
            ..Inventory::default()
        };
        let enough_held = Held {
            items: &enough.items,
            temp: &enough.temp,
        };
        assert_eq!(shop.items[1].most_buyable(&me, enough_held), 1);
    }
}
