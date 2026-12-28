use super::{Inventory, ItemId, Listing, int, owned_quantity};
use crate::state::RANK_THRESHOLDS;

const PALADIN: ItemId = ItemId(319);
const DOOM_KNIGHT: ItemId = ItemId(2083);
const WARLORD: ItemId = ItemId(407);
const SORCERER: ItemId = ItemId(408);
const ACOLYTE: ItemId = ItemId(409);
const RENEGADE: ItemId = ItemId(410);

const WARRIORS: [ItemId; 2] = [ItemId(16), ItemId(15654)];
const MAGES: [ItemId; 2] = [ItemId(17), ItemId(15653)];
const HEALERS: [ItemId; 2] = [ItemId(20), ItemId(15651)];
const ROGUES: [ItemId; 2] = [ItemId(18), ItemId(15652)];

pub(super) fn eligible(item: &Listing, inventory: &Inventory) -> Option<bool> {
    // BankController excludes classes. Avatar.getCPByID reads the first carried stack's iQty.
    let points = |id: ItemId| inventory.held_quantity(id.0);
    let variants = match item.item_id {
        PALADIN | DOOM_KNIGHT => {
            // Game.validateArmor overwrites the Warrior result when it reaches the Healer group.
            const RANK_TEN: i64 = RANK_THRESHOLDS[8];
            return Some(
                HEALERS
                    .into_iter()
                    .chain([ACOLYTE])
                    .any(|id| points(id) >= RANK_TEN),
            );
        }
        WARLORD => WARRIORS,
        SORCERER => MAGES,
        ACOLYTE => HEALERS,
        RENEGADE => ROGUES,
        _ => {
            return Some(item.gates.class.is_none_or(|(id, required)| {
                owned_quantity(inventory, id).unwrap_or(-1) >= required
            }));
        }
    };
    let required = int(&item.wire["iReqCP"]).filter(|&n| n >= 0)?;
    Some(variants.into_iter().any(|id| points(id) >= required))
}

#[cfg(test)]
mod tests {
    use super::super::{
        Inventory,
        PurchaseError::{self, Ineligible, Unsupported},
        Quests, World,
    };
    use serde_json::{Value, json};

    fn purchase(inventory: &Inventory, item: i64, required: Value) -> Result<(), PurchaseError> {
        let mut world = World::default();
        world.character.initialized = true;
        let mut quests = Quests::default();
        quests.apply(
            "loadShop",
            &json!({"shopinfo":{"ShopID":1,"items":[{
                "ShopItemID":2, "ItemID":item, "sType":"Class", "sES":"ar",
                "iCost":0, "iClass":16, "iReqCP":required
            }]}}),
        );
        let listing = &quests.shop().unwrap().items[0];
        quests.purchase(listing, 1, inventory, &world).map(|_| ())
    }

    #[test]
    fn trainer_classes_accept_either_variant_at_the_listed_points() {
        let mut inventory = Inventory::default();
        for (item, variants) in [
            (407, [16, 15654]),
            (408, [17, 15653]),
            (409, [20, 15651]),
            (410, [18, 15652]),
        ] {
            for id in variants {
                inventory.apply(
                    "loadInventoryBig",
                    &json!({"items":[
                        {"ItemID":id,"sType":"Class","iQty":899,"bEquip":1}
                    ]}),
                );
                assert_eq!(purchase(&inventory, item, json!(900)), Err(Ineligible));
                inventory.apply("addGoldExp", &json!({"iCP":1}));
                assert_eq!(purchase(&inventory, item, json!("900")), Ok(()));
            }
        }
    }

    #[test]
    fn paladin_and_doom_knight_use_the_final_healer_check() {
        let mut inventory = Inventory::default();
        inventory.apply(
            "loadInventoryBig",
            &json!({"items":[
                {"ItemID":16,"iQty":302500}, {"ItemID":20,"iQty":302499}
            ]}),
        );
        assert_eq!(purchase(&inventory, 319, json!(0)), Err(Ineligible));
        assert_eq!(purchase(&inventory, 2083, json!(0)), Err(Ineligible));
        for id in [20, 15651, 409] {
            inventory.apply(
                "loadInventoryBig",
                &json!({"items":[{"ItemID":id,"iQty":302500}]}),
            );
            assert_eq!(purchase(&inventory, 319, Value::Null), Ok(()));
            assert_eq!(purchase(&inventory, 2083, Value::Null), Ok(()));
            // The alternate DoomKnight listing uses the ordinary iClass requirement.
            assert_eq!(purchase(&inventory, 8523, json!(0)), Err(Ineligible));
        }
    }

    #[test]
    fn zero_points_still_requires_a_carried_variant_and_a_known_threshold() {
        let mut inventory = Inventory::default();
        inventory.apply("loadInventoryBig", &json!({"items":[]}));
        inventory.load_bank(&[json!({"ItemID":15654,"sType":"Class","iQty":900})]);
        assert_eq!(purchase(&inventory, 407, json!(0)), Err(Ineligible));
        inventory.apply(
            "loadInventoryBig",
            &json!({"items":[],"hitems":[{"ItemID":15654,"iQty":0}]}),
        );
        assert_eq!(purchase(&inventory, 407, json!(0)), Ok(()));
        assert_eq!(purchase(&inventory, 408, json!(0)), Err(Ineligible));
        for invalid in [Value::Null, json!("invalid"), json!(-1)] {
            assert_eq!(purchase(&inventory, 407, invalid), Err(Unsupported));
        }
    }
}
