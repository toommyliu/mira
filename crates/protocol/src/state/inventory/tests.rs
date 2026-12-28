use serde_json::json;

use super::*;
use crate::wire::{self, Message};

fn replay(state: &mut Inventory, packets: &[Value]) {
    for body in packets {
        let wire = json!({"t":"xt","b":{"r":-1,"o":body}}).to_string();
        let Message::Json(packet) = wire::parse(&wire).unwrap() else {
            panic!()
        };
        assert!(observes(&packet.cmd));
        state.apply(&packet.cmd, &packet.data);
    }
}

fn loaded() -> Inventory {
    let mut state = Inventory::default();
    replay(
        &mut state,
        &[
            json!({"cmd":"initUserData","uid":7,"data":{"iBagSlots":"3","iHouseSlots":2,"iBankSlots":3}}),
            json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":7,"CharItemID":"51","sName":" Gem ", "sType":"Resource","iQty":2,"iStk":10},
            {"ItemID":"7","CharItemID":52,"sName":"Gem","sType":"Resource","iQty":4,"iStk":10,"extra":{"kept":1}},
            {"ItemID":8,"CharItemID":53,"sName":"Mage","sType":"Class","sES":"ar","bEquip":1,"iQty":0}
        ],"hitems":[{"ItemID":9,"CharItemID":55,"sName":"Plant","sType":"Floor Item","iQty":3}],"bankCount":1}),
        ],
    );
    state
}

#[test]
fn unknown_containers_are_distinct_from_empty_snapshots() {
    let mut state = Inventory::default();
    assert!(!state.loaded());
    assert!(state.get(Place::Bag).is_none());
    assert!(state.get(Place::Temp).is_none());
    assert!(state.get(Place::Bank).is_none());
    state.apply("loadInventoryBig", &json!({"items":"invalid"}));
    assert!(!state.loaded());
    state.apply("loadInventoryBig", &json!({"items":[]}));
    assert!(state.loaded());
    assert!(state.get(Place::Bag).unwrap().is_empty());
    assert!(state.get(Place::House).unwrap().is_empty());
    assert_eq!(state.held_quantity(7), -1);
    state.apply("loadBank", &json!({"bitSuccess":0,"items":[]}));
    assert!(!state.bank_loaded());
    state.load_bank(&[]);
    assert!(state.bank_loaded());
    assert!(state.get(Place::Bank).unwrap().is_empty());
}

#[test]
fn sparse_changes_address_the_character_stack_and_keep_matching_order() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":{"7":{"CharItemID":52,"iQty":1,"iQtyNow":"9"}}}),
            json!({"cmd":"sellItem","CharItemID":52,"bitSuccess":0,"iQtyNow":0}),
            json!({"cmd":"sellItem","CharItemID":5.1E1,"iQty":1}),
        ],
    );
    let bag = state.get(Place::Bag).unwrap();
    assert_eq!(
        bag.by_name("gEm").map(|i| i.qty).collect::<Vec<_>>(),
        [1, 9]
    );
    let first = bag.by_char_id(CharItemId(51)).unwrap();
    assert_eq!(
        bag.by_name(first.name()).map(|i| i.qty).collect::<Vec<_>>(),
        [1]
    );
    assert!(bag.by_name(" gem").next().is_none());
    let second = bag.by_char_id(CharItemId(52)).unwrap();
    assert_eq!(second.wire()["extra"]["kept"], 1);
    assert_eq!(second.wire()["iQty"], 9);
    assert_eq!(state.held_quantity(7), 1);
    replay(
        &mut state,
        &[
            json!({"cmd":"removeItem","CharItemID":99,"ItemID":7,"iQty":3}),
            json!({"cmd":"removeItem","CharItemID":"51"}),
            json!({"cmd":"addItems","items":{"7":{"CharItemID":57,"sName":"Gem","iQty":1}}}),
            json!({"cmd":"addItems","items":{"7":{"CharItemID":52,"sName":"Ruby","iQty":-2}}}),
        ],
    );
    let bag = state.get(Place::Bag).unwrap();
    assert_eq!(
        bag.by_id(ItemId(7)).map(|i| i.qty).collect::<Vec<_>>(),
        [7, 1]
    );
    assert_eq!(
        bag.by_name("gem").next().unwrap().char_id,
        Some(CharItemId(57))
    );
    assert_eq!(bag.by_name("ruby").next().unwrap().qty, 7);
    assert!(bag.by_char_id(CharItemId(51)).is_none());
}

#[test]
fn quest_items_survive_sparse_pickups_and_disappear_when_consumed() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":{"99":{"sName":"Wing","bTemp":"1","iQty":"2","iStk":8}}}),
            json!({"cmd":"addItems","items":{"99":{"iQty":3},"9":{"iQty":1,"CharItemID":55}}}),
            json!({"cmd":"turnIn","sItems":" 99:2,bad,9:1,7:-1"}),
        ],
    );
    assert_eq!(state.held_quantity(99), 3);
    assert_eq!(state.held_quantity(7), 2);
    assert_eq!(
        state
            .get(Place::House)
            .unwrap()
            .by_name("plant")
            .next()
            .unwrap()
            .qty,
        3
    );
    state.remove_temp(ItemId(99), 3);
    assert_eq!(state.held_quantity(99), -1);
    state.apply("addItems", &json!({"items":{"99":{"iQty":1}}}));
    assert_eq!(
        state.get(Temp).unwrap().by_name("wing").next().unwrap().qty,
        1
    );
    assert!(state.get(Bag).unwrap().by_id(ItemId(99)).next().is_none());
}

#[test]
fn definitions_supply_sparse_award_metadata_without_creating_ownership_or_drops() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"getQuests","quests":{"40":{
                "oItems":{"12":{"sName":"Claw","bTemp":true,"iStk":25}},
                "oRewards":{"itemsC":[{"ItemID":15,"sName":"Medal","sType":"Resource"}]}
            }}}),
            json!({"cmd":"monsterDrops","items":{"14":{"sName":"Hide","sType":"Resource"}}}),
        ],
    );
    assert_eq!(state.held_quantity(12), -1);
    assert_eq!(state.held_quantity(15), -1);
    assert!(state.get(Drops).unwrap().is_empty());
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":{"12":{"iQty":2},"15":{"CharItemID":54,"iQty":1}}}),
            json!({"cmd":"dropItem","items":{"14":{"iQty":3}}}),
        ],
    );
    let claw = state.get(Temp).unwrap().by_name("claw").next().unwrap();
    assert_eq!((claw.qty, claw.number("iStk")), (2, Some(25)));
    let medal = state.get(Bag).unwrap().by_char_id(CharItemId(54)).unwrap();
    assert_eq!((medal.name(), medal.pool), ("Medal", Pool::Misc));
    assert_eq!(
        state
            .get(Drops)
            .unwrap()
            .by_name("hide")
            .next()
            .unwrap()
            .qty,
        3
    );
}

#[test]
fn sparse_reawards_reuse_item_details_without_reviving_equipment_or_character_ids() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":{"50":{"CharItemID":15,"sName":"Blade","iQty":1,
            "sType":"Sword","sES":"Weapon","bEquip":1,"EnhID":99}}}),
            json!({"cmd":"removeItem","CharItemID":15}),
            json!({"cmd":"dropItem","items":{"50":{"iQty":1}}}),
        ],
    );
    let drop = state.get(Drops).unwrap().by_name("blade").next().unwrap();
    assert!(drop.char_id.is_none() && !drop.flag("bEquip") && drop.number("EnhID").is_none());
    assert!(state.reject_drop(ItemId(50), Instant::now()));
    replay(
        &mut state,
        &[
            json!({"cmd":"dropItem","items":{"50":{"iQty":2}}}),
            json!({"cmd":"getDrop","bSuccess":1,"ItemID":50,"CharItemID":16}),
            json!({"cmd":"addItems","items":{"50":{"CharItemID":17,"iQty":1}}}),
            json!({"cmd":"addItems","items":{"50":{"CharItemID":16,"sName":false,"iQty":-1}}}),
            json!({"cmd":"sellItem","CharItemID":16,"iQty":1}),
        ],
    );
    let blade = state.get(Bag).unwrap().by_name("blade").next().unwrap();
    assert_eq!(
        (blade.char_id, blade.qty, blade.text("sES")),
        (Some(CharItemId(17)), 1, "Weapon")
    );
}

#[test]
fn classes_have_one_owned_copy_while_quests_see_points() {
    let mut state = loaded();
    assert_eq!(state.held_quantity(8), 0);
    let mage = state
        .get(Place::Bag)
        .unwrap()
        .by_id(ItemId(8))
        .next()
        .unwrap();
    assert_eq!((mage.quantity(), mage.class_rank()), (1, Some(1)));
    replay(
        &mut state,
        &[
            json!({"cmd":"addGoldExp","iCP":"900"}),
            json!({"cmd":"addItems","items":{"8":{"bBank":1,"CharItemID":53,"iQtyNow":3600}}}),
        ],
    );
    let mage = state
        .get(Place::Bag)
        .unwrap()
        .by_id(ItemId(8))
        .next()
        .unwrap();
    assert_eq!((mage.quantity(), mage.class_rank()), (1, Some(3)));
    assert_eq!(state.held_quantity(8), 3600);
    state.apply("turnIn", &json!({"sItems":"8:1"}));
    assert_eq!(state.held_quantity(8), -1);
}

#[test]
fn class_change_can_arrive_before_the_equipment_receipt() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":{"10":{"CharItemID":14,"sName":"Rogue","iQty":0,"sType":"Class","sES":"ar"}}}),
            json!({"cmd":"updateClass","sClassName":"Rogue","iCP":1200}),
            json!({"cmd":"equipItem","ItemID":10}),
            json!({"cmd":"addGoldExp","iCP":440}),
        ],
    );
    assert_eq!(state.held_quantity(8), 0);
    assert_eq!(state.held_quantity(10), 1640);
    assert_eq!(
        state.get(Bag).unwrap().equipped().next().unwrap().name(),
        "Rogue"
    );
}

#[test]
fn bank_batches_merge_and_only_a_complete_snapshot_replaces_them() {
    let mut state = loaded();
    state.apply(
        "addItems",
        &json!({"items":{"5":{"CharItemID":15,"bBank":1,"iQty":1,"iQtyNow":4}}}),
    );
    assert_eq!(state.bank_count(), Some(1));
    assert!(state.get(Bank).is_none());
    state.apply(
        "loadBank",
        &json!({"bitSuccess":1,"items":[{"ItemID":5,"CharItemID":15,"sName":"Dust","iQty":4}]}),
    );
    assert!(
        state.get(Bank).is_none(),
        "a single category cannot establish absence"
    );
    state.load_bank(&[json!({"ItemID":5,"CharItemID":15,"sName":"Dust","iQty":4})]);
    replay(
        &mut state,
        &[
            json!({"cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":6,"CharItemID":16,"sName":"Ash","iQty":1}]}),
            json!({"cmd":"addItems","items":{"5":{"CharItemID":15,"iQty":1}}}),
            json!({"cmd":"removeItem","CharItemID":15,"iQtyNow":3}),
        ],
    );
    let bank = state.get(Bank).unwrap();
    assert_eq!(
        bank.iter()
            .map(|item| (item.name(), item.qty))
            .collect::<Vec<_>>(),
        [("Dust", 3), ("Ash", 1)]
    );
    assert_eq!(state.bank_count(), Some(2));
    assert_eq!(state.held_quantity(5), -1);
    state.load_bank(&[]);
    assert_eq!(state.bank_count(), Some(0));
    assert!(state.get(Bank).unwrap().is_empty());
}

#[test]
fn capacity_accounts_for_numeric_items_and_merge_costs_in_the_incoming_pool() {
    let mut state = loaded();
    state.apply(
        "initUserData",
        &json!({"data":{"iBagSlots":2,"iHouseSlots":1}}),
    );
    state.apply(
        "addItems",
        &json!({"items":{"30":{"sType":"Item","sMeta":" 42 ","CharItemID":45,"iQty":1}}}),
    );
    let bag = state.get(Bag).unwrap();
    assert_eq!((bag.count(Pool::Misc), bag.count(Pool::Bag)), (2, 1));
    let reward = json!({"ItemID":100,"sType":"Resource","iQty":1,"TokID":7,"TokQty":1,
                        "turnin":[{"ItemID":7,"iQty":1}]});
    assert_eq!(state.has_space_for(&reward, None, None), Some(false));
    assert_eq!(state.has_space_for(&reward, Some(1), None), Some(true));
    assert_eq!(
        state.has_space_for(&reward, None, Some(Pool::Misc)),
        Some(true)
    );
    assert_eq!(
        state.has_space_for(&reward, None, Some(Pool::Bag)),
        Some(false)
    );
    assert_eq!(
        state.has_space_for(&json!({"sType":"Class"}), None, None),
        Some(true)
    );
    assert_eq!(
        state.has_space_for(&json!({"sType":"House"}), None, None),
        Some(false)
    );
}

#[test]
fn sparse_awards_keep_their_bank_location_across_load_attempts() {
    let mut game = crate::state::GameState::default();
    let now = std::time::Instant::now();
    game.apply("loadInventoryBig", &json!({"items":[],"bankCount":1}), now);
    game.apply(
        "addItems",
        &json!({"items":{"5":{"CharItemID":"15","bBank":"1","iQty":3}}}),
        now,
    );
    let first = game.inventory.begin_bank_load();
    let award = json!({"items":{"5":{"CharItemID":15,"iQty":1}}});
    game.apply("addItems", &award, now);
    assert_eq!(game.inventory.held_quantity(5), -1);
    game.inventory.cancel_bank_load(first);

    let retry = game.inventory.begin_bank_load();
    game.apply("addItems", &award, now);
    game.apply(
        "buyItem",
        &json!({"bitSuccess":1,"CharItemID":15,"iQty":2}),
        now,
    );
    game.apply(
        "addItems",
        &json!({"items":{"5":{"CharItemID":16,"iQty":2}}}),
        now,
    );
    game.inventory.finish_bank_load(
        retry,
        &[json!({"ItemID":5,"CharItemID":15,"sName":"Dust","iQty":9})],
    );
    let bag = game.inventory.get(Bag).unwrap();
    assert!(bag.by_char_id(CharItemId(15)).is_none());
    assert_eq!(bag.by_char_id(CharItemId(16)).unwrap().qty, 2);
    let bank = game.inventory.get(Bank).unwrap();
    assert_eq!(bank.by_char_id(CharItemId(15)).unwrap().qty, 12);
    assert_eq!(game.inventory.bank_count(), Some(1));
}

#[test]
fn a_bank_removal_identifies_the_stack_across_cancelled_loads() {
    let mut game = crate::state::GameState::default();
    let now = std::time::Instant::now();
    game.apply("loadInventoryBig", &json!({"items":[],"bankCount":1}), now);
    let first = game.inventory.begin_bank_load();
    game.apply(
        "removeItem",
        &json!({"bBank":1,"CharItemID":71,"iQtyNow":3}),
        now,
    );
    game.inventory.cancel_bank_load(first);
    game.apply(
        "addItems",
        &json!({"items":{"13":{"CharItemID":"71","iQty":1}}}),
        now,
    );
    assert_eq!(game.inventory.held_quantity(13), -1);

    let retry = game.inventory.begin_bank_load();
    game.apply(
        "buyItem",
        &json!({"bitSuccess":1,"CharItemID":71,"iQty":2}),
        now,
    );
    game.inventory.finish_bank_load(
        retry,
        &[json!({"ItemID":13,"CharItemID":71,"sName":"Ore","iQty":9})],
    );
    let bank = game.inventory.get(Bank).unwrap();
    assert_eq!(bank.by_char_id(CharItemId(71)).unwrap().qty, 11);
    assert_eq!(game.inventory.held_quantity(13), -1);
    assert_eq!(game.inventory.bank_count(), Some(1));
}

#[test]
fn a_complete_snapshot_supersedes_bank_ownership_from_a_removal() {
    let mut state = loaded();
    let award = json!({"items":{"13":{"CharItemID":71,"iQty":1}}});
    state.apply(
        "removeItem",
        &json!({"bBank":1,"CharItemID":71,"iQtyNow":3}),
    );
    state.apply("addItems", &award);
    assert_eq!(state.held_quantity(13), -1);
    state.load_bank(&[]);
    state.apply("addItems", &award);
    assert_eq!(state.held_quantity(13), 1);
    assert!(state.get(Bank).unwrap().is_empty());
}

#[test]
fn first_bank_snapshot_supplies_the_baseline_for_receipts_in_flight() {
    let mut state = loaded();
    // This award predates the request, so the snapshot already includes it.
    let award = json!({"items":{"5":{"CharItemID":15,"bBank":1,"iQty":1}}});
    state.apply("addItems", &award);
    let request = state.begin_bank_load();
    state.apply("addItems", &award);
    state.apply(
        "addItems",
        &json!({"items":{"5":{"CharItemID":15,"iQty":1}}}),
    );
    state.apply("removeItem", &json!({"bBank":1,"CharItemID":16,"iQty":2}));
    state.apply(
        "addItems",
        &json!({"items":{"6":{"bBank":1,"CharItemID":17,"iQty":3}}}),
    );
    state.apply("removeItem", &json!({"CharItemID":17,"iQtyNow":2}));
    state.finish_bank_load(
        request,
        &[
            json!({"ItemID":5,"CharItemID":15,"sName":"Dust","iQty":4}),
            json!({"ItemID":5,"CharItemID":16,"sName":"Dust","iQty":10}),
            json!({"ItemID":6,"CharItemID":17,"sName":"Ash","iQty":5}),
        ],
    );
    let bank = state.get(Bank).unwrap();
    let quantity = |id| bank.by_char_id(CharItemId(id)).unwrap().qty;
    assert_eq!([quantity(15), quantity(16), quantity(17)], [6, 8, 2]);
    assert!(state.get(Bag).unwrap().by_char_id(CharItemId(15)).is_none());
    assert_eq!(state.bank_count(), Some(3));
}

#[test]
fn an_old_bank_request_cannot_finish_or_cancel_the_next_characters_load() {
    let mut game = crate::state::GameState::default();
    let old = game.inventory.begin_bank_load();
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "true", "27", "another"]),
        std::time::Instant::now(),
    );
    let current = game.inventory.begin_bank_load();
    game.inventory
        .finish_bank_load(old, &[json!({"ItemID":7,"iQty":5})]);
    assert!(!game.inventory.bank_loaded());
    game.inventory.cancel_bank_load(old);
    game.inventory.finish_bank_load(current, &[]);
    assert!(game.inventory.get(Bank).unwrap().is_empty());
}

#[test]
fn bank_snapshots_preserve_transfers_acknowledged_while_loading() {
    for late in [true, false] {
        let mut state = loaded();
        let request = state.begin_bank_load();
        if !late {
            state.finish_bank_load(
                request,
                &[json!({"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2})],
            );
        }
        let transfer = json!({"ItemID":7,"CharItemID":51,"bSuccess":1});
        state.apply("bankFromInv", &transfer);
        if late {
            state.finish_bank_load(request, &[]);
        }
        assert_eq!(state.bank_count(), Some(1));
        assert_eq!(state.get(Bank).unwrap().len(), 1);
        assert_eq!(
            state
                .get(Bank)
                .unwrap()
                .by_char_id(CharItemId(51))
                .unwrap()
                .qty,
            2
        );
        assert_eq!(
            state
                .get(Bag)
                .unwrap()
                .by_char_id(CharItemId(52))
                .unwrap()
                .qty,
            4
        );

        let first = state.begin_bank_load();
        let next = state.begin_bank_load();
        state.apply("bankToInv", &transfer);
        state.finish_bank_load(
            next,
            &[
                json!({"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2}),
                json!({"ItemID":7,"CharItemID":60,"sName":"Gem","iQty":3}),
            ],
        );
        state.finish_bank_load(first, &[]);
        assert_eq!(state.get(Bag).unwrap().by_id(ItemId(7)).count(), 2);
        let bank = state.get(Bank).unwrap();
        assert!(bank.by_char_id(CharItemId(51)).is_none());
        assert_eq!(bank.by_char_id(CharItemId(60)).unwrap().qty, 3);
        assert_eq!(state.bank_count(), Some(1));
    }
}

#[test]
fn deposit_replies_agree_with_the_moved_stack() {
    let outcomes = [
        json!({"cmd":"bankFromInv","ItemID":7,"CharItemID":52,"bSuccess":"True"}),
        json!({"cmd":"bankFromInv","ItemID":7,"CharItemID":52,"bSuccess":2}),
        json!({"cmd":"bankFromInv","ItemID":7,"CharItemID":52}),
    ]
    .map(|body| {
        let mut state = loaded();
        state.load_bank(&[]);
        state.apply("bankFromInv", &body);
        let reply: crate::packet::inventory::BankFromInvPacket =
            serde_json::from_value(body).unwrap();
        let moved = state
            .get(Bank)
            .unwrap()
            .by_char_id(CharItemId(52))
            .is_some();
        (reply.success, moved)
    });
    assert_eq!(outcomes, [(true, true), (false, false), (false, false)]);
}

#[test]
fn bank_moves_take_only_the_addressed_stack_and_charge_only_gold_slots() {
    let mut state = loaded();
    state.load_bank(&[
        json!({"ItemID":12, "CharItemID":70, "sName":"Lamp", "sType":"Wall Item","iQty":2,"bCoins":1}),
        json!({"ItemID":13, "CharItemID":71, "sName":"Ore", "sType":"Resource","iQty":4,"bCoins":0}),
    ]);
    replay(
        &mut state,
        &[
            json!({"cmd":"bankFromInv","ItemID":7,"CharItemID":52,"bSuccess":0}),
            json!({"cmd":"bankSwapInv","invItemID":7,"bankItemID":999}),
        ],
    );
    assert_eq!(state.get(Bag).unwrap().by_id(ItemId(7)).count(), 2);
    assert_eq!(state.bank_count(), Some(1));
    replay(
        &mut state,
        &[
            json!({"cmd":"bankFromInv","ItemID":"7","CharItemID":52,"bSuccess":"1"}),
            json!({"cmd":"bankSwapInv","invItemID":"9","bankItemID":12}),
            json!({"cmd":"addItems","items":{"7":{"CharItemID":52,"bBank":"1","iQtyNow":6}}}),
            json!({"cmd":"removeItem","bBank":1,"CharItemID":71,"iQtyNow":3}),
        ],
    );
    assert_eq!(state.held_quantity(7), 2);
    assert_eq!(state.bank_count(), Some(3));
    let bank = state.get(Bank).unwrap();
    assert_eq!(
        bank.by_name("plant").next().unwrap().char_id,
        Some(CharItemId(55))
    );
    assert_eq!(bank.by_char_id(CharItemId(52)).unwrap().qty, 6);
    assert_eq!(bank.by_char_id(CharItemId(71)).unwrap().qty, 3);
    assert_eq!(
        state
            .get(House)
            .unwrap()
            .by_name("lamp")
            .next()
            .unwrap()
            .qty,
        2
    );
    replay(
        &mut state,
        &[
            json!({"cmd":"bankToInv","ItemID":9}),
            json!({"cmd":"bankToInv","ItemID":7}),
            json!({"cmd":"removeItem","bBank":1,"CharItemID":71,"iQty":4}),
        ],
    );
    assert_eq!(state.bank_count(), Some(0));
    assert!(state.get(Bank).unwrap().is_empty());
    assert_eq!(state.get(House).unwrap().len(), 2);
    assert_eq!(
        state
            .get(Bag)
            .unwrap()
            .by_id(ItemId(7))
            .map(|i| i.qty)
            .collect::<Vec<_>>(),
        [2, 6]
    );
}

#[test]
fn drops_merge_until_accepted_or_rejected_and_use_receipt_quantities() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"dropItem","items":{"18":{"sName":"Hood","sType":"Helm","sES":"he","iQty":1,"iStk":5}}}),
            json!({"cmd":"dropItem","items":{"18":{"iQty":"2"},"7":{"iQty":2}}}),
            json!({"cmd":"getDrop","ItemID":18,"bSuccess":false}),
        ],
    );
    let drops = state.get(Drops).unwrap();
    assert_eq!(drops.by_name("hood").next().unwrap().qty, 3);
    assert_eq!(drops.by_name("gem").next().unwrap().qty, 2);
    assert!(state.reject_drop(ItemId(7), Instant::now()));
    assert!(!state.reject_drop(ItemId(7), Instant::now()));
    assert_eq!(state.held_quantity(7), 2);
    replay(
        &mut state,
        &[
            json!({"cmd":"getDrop","ItemID":18,"CharItemID":"123","iQty":3,"iQtyNow":"2","bSuccess":1,
               "EnhID":"9","EnhPatternID":2,"EnhLvl":7}),
        ],
    );
    assert!(state.get(Drops).unwrap().is_empty());
    let hood = state.get(Bag).unwrap().by_char_id(CharItemId(123)).unwrap();
    assert_eq!(
        (hood.name(), hood.qty, hood.number("EnhLvl")),
        ("Hood", 2, Some(7))
    );
    assert_eq!(hood.wire()["iQty"], 2);
}

fn send_pickup(state: &mut Inventory, id: ItemId, now: Instant) {
    let mut sent = false;
    let result = state.accept_drop(id, now, || {
        sent = true;
        Ok::<_, ()>(())
    });
    assert_eq!((result, sent), (Ok(true), true));
}

#[test]
fn a_pickup_closes_all_matching_offers_and_prefers_receipt_quantities() {
    for (receipt, expected) in [
        (json!({"ItemID":18,"bSuccess":1,"CharItemID":123}), 3),
        (
            json!({"ItemID":18,"bSuccess":1,"CharItemID":123,"iQty":"5"}),
            5,
        ),
        (
            json!({"ItemID":18,"bSuccess":1,"CharItemID":123,"iQty":5,"iQtyNow":"4"}),
            4,
        ),
    ] {
        let mut state = loaded();
        let now = Instant::now();
        state.apply(
            "dropItem",
            &json!({"items":{"18":{"sName":"Hood","iQty":3}}}),
        );
        send_pickup(&mut state, ItemId(18), now);
        replay(
            &mut state,
            &[
                json!({"cmd":"dropItem","items":{"18":{"iQty":2},"7":{"iQty":1}}}),
                json!({"cmd":"getDrop","ItemID":7,"bSuccess":false}),
            ],
        );
        assert!(!state.reject_drop(ItemId(18), now));
        state.apply("getDrop", &receipt);
        assert_eq!(state.held_quantity(18), expected);
        let drops = state.get(Drops).unwrap();
        assert_eq!(drops.len(), 1);
        assert_eq!(drops.by_id(ItemId(7)).next().unwrap().qty, 1);
    }
}

#[test]
fn a_drop_rejected_after_timeout_still_supplies_a_late_receipt() {
    let mut state = loaded();
    let now = Instant::now();
    state.apply(
        "dropItem",
        &json!({"items":{"18":{"sName":"Hood","iQty":3}}}),
    );
    send_pickup(&mut state, ItemId(18), now);
    assert!(state.reject_drop(ItemId(18), now + REPLY_TIMEOUT));
    assert!(state.get(Drops).unwrap().is_empty());
    state.apply(
        "getDrop",
        &json!({"ItemID":18,"CharItemID":123,"bSuccess":1}),
    );
    let hood = state.get(Bag).unwrap().by_name("hood").next().unwrap();
    assert_eq!(hood.qty, 3);
}

#[test]
fn a_late_pickup_after_a_retry_cannot_unlock_the_next_offer() {
    let now = Instant::now();
    let retry = now + REPLY_TIMEOUT;
    let mut state = loaded();
    let offer = json!({"items":{"18":{"sName":"Hood","iQty":3}}});
    let success = json!({"ItemID":18,"CharItemID":123,"bSuccess":1});
    let failure = json!({"ItemID":18,"bSuccess":0});
    state.apply("dropItem", &offer);
    send_pickup(&mut state, ItemId(18), now);
    send_pickup(&mut state, ItemId(18), retry);
    state.apply("getDrop", &success);
    state.apply("dropItem", &offer);
    send_pickup(&mut state, ItemId(18), retry);
    let receipt = state.pickup_receipt(ItemId(18)).unwrap();
    state.apply("getDrop", &failure);
    assert_eq!(receipt.result(), None);
    assert!(!state.reject_drop(ItemId(18), retry));
    state.apply("getDrop", &success);
    assert_eq!(receipt.result(), Some(true));
    assert_eq!(state.held_quantity(18), 6);
}

#[test]
fn a_lost_pickup_does_not_delay_declines_on_later_offers() {
    let mut state = loaded();
    let now = Instant::now();
    let id = ItemId(18);
    state.apply(
        "dropItem",
        &json!({"items":{"18":{"sName":"Hood","iQty":1}}}),
    );
    send_pickup(&mut state, id, now);
    send_pickup(&mut state, id, now + std::time::Duration::from_secs(55));
    let later = now + std::time::Duration::from_secs(61);
    send_pickup(&mut state, id, later);
    let receipt = state.pickup_receipt(id).unwrap();
    state.apply("getDrop", &json!({"ItemID":18,"bSuccess":0}));
    assert_eq!(receipt.result(), None);
    state.apply("getDrop", &json!({"ItemID":18,"bSuccess":0}));
    assert_eq!(receipt.result(), Some(false));
    assert!(state.reject_drop(id, later));

    state.apply(
        "dropItem",
        &json!({"items":{"18":{"sName":"Hood","iQty":1}}}),
    );
    send_pickup(&mut state, id, later);
    send_pickup(&mut state, id, later + std::time::Duration::from_secs(59));
    let receipt = state.pickup_receipt(id).unwrap();
    let mut game = crate::state::GameState {
        inventory: state,
        ..Default::default()
    };
    let reply = later + std::time::Duration::from_secs(61);
    game.apply("getDrop", &json!({"ItemID":18,"bSuccess":0}), reply);
    assert_eq!(receipt.result(), Some(false));
    assert!(game.inventory.reject_drop(id, reply));
}

#[test]
fn picking_up_new_drops_does_not_renew_a_lost_attempt() {
    let mut state = loaded();
    let start = Instant::now();
    let id = ItemId(18);
    let drop = json!({"items":{"18":{"sName":"Hood","iQty":1}}});
    state.apply("dropItem", &drop);
    send_pickup(&mut state, id, start);
    for seconds in [6, 25, 50] {
        send_pickup(
            &mut state,
            id,
            start + std::time::Duration::from_secs(seconds),
        );
        state.apply(
            "getDrop",
            &json!({"ItemID":18,"CharItemID":123,"bSuccess":1}),
        );
        state.apply("dropItem", &drop);
    }
    let now = start + std::time::Duration::from_secs(75);
    send_pickup(&mut state, id, now);
    let receipt = state.pickup_receipt(id).unwrap();
    state.apply("getDrop", &json!({"ItemID":18,"bSuccess":0}));
    assert_eq!(receipt.result(), Some(false));
    assert!(state.reject_drop(id, now));
}

#[test]
fn a_burst_of_pickups_never_evicts_an_active_request() {
    let mut state = loaded();
    let now = Instant::now();
    let last = ItemId(100 + MAX_PICKUPS as i64);
    for id in 100..=last.0 {
        state.apply("dropItem", &json!({"items":[{"ItemID":id,"iQty":1}]}));
        if id < last.0 {
            send_pickup(&mut state, ItemId(id), now);
        }
    }
    assert_eq!(
        state.accept_drop::<()>(last, now, || panic!("untracked send")),
        Ok(false)
    );
    assert!(!state.reject_drop(ItemId(100), now));
    send_pickup(&mut state, last, now + REPLY_TIMEOUT);
    assert_eq!(state.pickups.len(), MAX_PICKUPS);
}

#[test]
fn slot_equipment_costumes_and_enhancements_change_independently() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":[
                {"ItemID":21,"CharItemID":121,"sName":"Hat","sType":"Helm","sES":"he","iQty":1,"bEquip":1,"bWear":1},
                {"ItemID":22,"CharItemID":122,"sName":"Hood","sType":"Helm","sES":"he","iQty":1,"bWear":0}
            ]}),
            json!({"cmd":"equipItem","ItemID":"22","uid":7}),
            json!({"cmd":"equipItem","ItemID":"21","uid":7,"bSuccess":false}),
            json!({"cmd":"wearItem","ItemID":22,"success":false}),
            json!({"cmd":"enhanceItemShop","ItemIDs":[21,"22"],"EnhID":11,"EnhPID":5,"EnhLvl":10}),
            json!({"cmd":"enhanceItemShop","ItemIDs":[22],"EnhID":17,"bitSuccess":0}),
        ],
    );
    let bag = state.get(Bag).unwrap();
    let hat = bag.by_name("hat").next().unwrap();
    let hood = bag.by_name("hood").next().unwrap();
    assert!(hat.flag("bWear") && !hat.flag("bEquip"));
    assert!(hood.flag("bEquip") && !hood.flag("bWear"));
    assert_eq!(hat.number("EnhPatternID"), Some(5));
    assert_eq!(hood.number("EnhID"), Some(11));
    replay(
        &mut state,
        &[
            json!({"cmd":"wearLoadout","costume":{"he":{"ItemID":"22"}}}),
            json!({"cmd":"unequipItem","ItemID":22}),
            json!({"cmd":"enhanceItemLocal","ItemID":22,"EnhID":12,"EnhLvl":"30"}),
        ],
    );
    let bag = state.get(Bag).unwrap();
    assert!(!bag.by_name("hat").next().unwrap().flag("bWear"));
    let hood = bag.by_name("hood").next().unwrap();
    assert!(hood.flag("bWear") && !hood.flag("bEquip"));
    assert_eq!(hood.number("EnhLvl"), Some(30));
    assert_eq!(hood.number("EnhPatternID"), Some(5));
}

#[test]
fn a_sparse_purchase_inherits_the_exact_listing() {
    let mut state = loaded();
    state.buy(
        &json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":201,"iQty":4}),
        Some(OrderedItem {
            id: ItemId(44),
            listing: Some(json!({"ItemID":44,"ShopItemID":91,"sName":"Limited Poster","sType":"Wall Item","iQty":2})),
        }),
    );
    let poster = state
        .get(House)
        .unwrap()
        .by_char_id(CharItemId(201))
        .unwrap();
    assert_eq!(
        (poster.id, poster.name(), poster.qty),
        (ItemId(44), "Limited Poster", 4)
    );
}

#[test]
fn wheel_updates_the_token_stack_and_awards_the_prize_and_bonus_items() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"addItems","items":[{"ItemID":18927,"CharItemID":71,"iQty":4}]}),
            json!({"cmd":"Wheel","charItem1":71,"charItem2":72,"dropQty":3,
            "dropItems":{"18927":{"sName":"Treasure Potion"},"19189":{"sName":"Daily XP"}},
            "Item":{"ItemID":730,"sName":"Rare Hat","sType":"Helm","bBank":1},"CharItemID":73,
            "items":{"731":{"iQty":2}}}),
        ],
    );
    let bag = state.get(Bag).unwrap();
    assert_eq!(bag.by_char_id(CharItemId(71)).unwrap().qty, 7);
    assert_eq!(bag.by_char_id(CharItemId(72)).unwrap().id, ItemId(19189));
    assert_eq!(bag.by_char_id(CharItemId(73)).unwrap().name(), "Rare Hat");
    assert_eq!(state.held_quantity(731), 2);
}

#[test]
fn a_plain_enhancement_replaces_the_proc_on_every_matching_stack() {
    let mut state = loaded();
    replay(
        &mut state,
        &[
            json!({"cmd":"enhanceItemShop","ItemIDs":[7],"EnhID":9,"ProcID":17}),
            json!({"cmd":"enhanceItemShop","ItemIDs":[7],"EnhID":10}),
        ],
    );
    for item in state.get(Bag).unwrap().by_id(ItemId(7)) {
        assert_eq!(item.number("EnhID"), Some(10));
        assert_eq!(item.number("ProcID"), None);
    }
}

#[test]
fn spending_the_last_scroll_clears_the_item_action() {
    let mut game = crate::state::GameState::default();
    let now = std::time::Instant::now();
    game.apply(
        "loadInventoryBig",
        &json!({"items":[{
            "ItemID":10, "CharItemID":110, "sName":"Scroll of Enrage",
            "sType":"Item", "sLink":"scroll", "sMeta":"42", "iQty":2
        },{
            "ItemID":10, "CharItemID":111, "sName":"Scroll of Enrage",
            "sType":"Item", "sLink":"scroll", "sMeta":"42", "iQty":1
        }]}),
        now,
    );
    game.sent("%xt%zm%geia%77%scroll%42%10%", now);
    let used = json!({"CharItemID":110, "iQty":1});
    game.apply("removeItem", &used, now);
    assert_eq!(game.world.character.item, Some(ItemId(10)));
    assert!(game.inventory.consumable_equipped());
    game.apply("removeItem", &used, now);
    assert_eq!(game.world.character.item, Some(ItemId(10)));
    assert!(game.inventory.consumable_equipped());
    game.apply("removeItem", &json!({"CharItemID":111,"iQty":1}), now);
    assert_eq!(game.world.character.item, None);
    assert!(!game.inventory.consumable_equipped());
}
