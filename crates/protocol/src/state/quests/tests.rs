use super::*;
use crate::packet::inventory::REPLY_TIMEOUT;
use crate::wire::{self, Message};
use crate::{ItemId, ShopId, state::GameState};
use serde_json::json;
use std::time::{Duration, Instant};

fn session() -> GameState {
    let mut game = GameState::default();
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "true", "7", "player"]),
        Instant::now(),
    );
    game
}

fn status(game: &GameState, id: i64) -> Status {
    game.quests.status(
        game.quests.get(QuestId(id)).unwrap(),
        &game.inventory,
        &game.world,
    )
}

fn most(game: &GameState, id: i64) -> i64 {
    game.quests
        .max_turn_ins(game.quests.get(QuestId(id)).unwrap(), &game.inventory)
}

fn packet(state: &mut GameState, data: Value) {
    let frame = json!({"t":"xt","b":{"r":-1,"o":data}}).to_string();
    let Message::Json(message) = wire::parse(&frame).unwrap() else {
        panic!()
    };
    assert!(GameState::observes(&message.cmd));
    state.apply(&message.cmd, &message.data, Instant::now());
}

#[test]
fn acceptance_and_completion_follow_the_matching_server_replies() {
    let mut state = session();
    let id = QuestId(30);
    packet(
        &mut state,
        json!({"cmd":"loadInventoryBig","items":[{"ItemID":101,"iQty":5,"sName":"Health Potion"}]}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests","quests":{"30":{
            "QuestID":30, "sName":"Potion Run",
            "turnin":[{"ItemID":"101","iQty":2}],
            "oItems":{"101":{"ItemID":101,"sName":"Health Potion"}},
            "reward":[{"ItemID":600,"iQty":1,"iRate":100,"iType":2},
                      {"ItemID":601,"iQty":1,"iRate":100,"iType":2}]
        }}}),
    );
    packet(
        &mut state,
        json!({"cmd":"acceptQuest","QuestID":30,"bSuccess":0}),
    );
    assert!(!state.quests.accepted(id));
    packet(
        &mut state,
        json!({"cmd":"acceptQuest","QuestID":"30","bSuccess":"1"}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests2","quests":{"30":{"QuestID":30,"sName":"New name"}}}),
    );
    packet(&mut state, json!({"cmd":"ccqr","QuestID":15,"bSuccess":1}));
    packet(
        &mut state,
        json!({"cmd":"ccqr","QuestID":30,"bSuccess":false}),
    );
    let quest = state.quests.get(id).unwrap();
    assert_eq!(quest.name, "Potion Run");
    assert_eq!(quest.requirements[0].name, "Health Potion");
    assert!(quest.needs_choice());
    assert!(quest.offers(ItemId(600)));
    assert!(!quest.offers(ItemId(602)));
    assert_eq!(status(&state, 30), Status::InProgress);
    assert_eq!(most(&state, 30), 2);
    packet(
        &mut state,
        json!({"cmd":"ccqr","QuestID":"30","bSuccess":true}),
    );
    assert!(!state.quests.accepted(id));
    assert_eq!(status(&state, 30), Status::Available);
    packet(
        &mut state,
        json!({"cmd":"acceptQuest","QuestID":30,"bSuccess":1}),
    );
    assert!(state.quests.abandon(id));
    assert!(!state.quests.abandon(id));
    assert!(state.quests.get(id).is_some());
}

#[test]
fn progress_uses_self_base36_slots_and_independent_reset_bits() {
    let mut state = session();
    packet(
        &mut state,
        json!({"cmd":"initUserData","uid":7,"data":{
            "strQuests":"00A","strQuests2":"00Z","iw0":2.147483648e9,"id0":"0","im0":0
        }}),
    );
    packet(
        &mut state,
        json!({"cmd":"initUserData","uid":8,"data":{"strQuests":"000","iw0":0}}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests2","quests":{
            "1":{"QuestID":1,"bOnce":"1","iSlot":"2","iValue":11},
            "2":{"QuestID":2,"bOnce":1,"iSlot":102,"iValue":35},
            "3":{"QuestID":3,"sField":"iw0","iIndex":31,"iSlot":2,"iValue":10},
            "4":{"QuestID":4,"sField":"id0","iIndex":2},
            "5":{"QuestID":5,"sField":"im0","iIndex":0},
            "6":{"QuestID":6,"bOnce":1,"iSlot":-1},
            "7":{"QuestID":7,"iSlot":160,"iValue":1},
            "8":{"QuestID":8,"iSlot":250,"iValue":1},
            "9":{"QuestID":9,"iSlot":2,"iValue":36}
        }}),
    );

    assert_eq!(status(&state, 1), Status::Available);
    assert_eq!(status(&state, 2), Status::Done);
    assert_eq!(status(&state, 3), Status::WaitingForReset);
    assert_eq!(status(&state, 6), Status::Locked);
    assert_eq!(status(&state, 7), Status::Available);
    assert_eq!(status(&state, 8), Status::Locked);
    for id in [7, 8, 9] {
        assert!(!state.quests.fake_complete(QuestId(id)));
    }
    assert_eq!(
        state.quests.history(state.quests.get(QuestId(3)).unwrap()),
        History {
            completed: true,
            on_cooldown: true
        }
    );
    packet(
        &mut state,
        json!({"cmd":"updateQuest","iIndex":2,"iValue":"11"}),
    );
    packet(
        &mut state,
        json!({"cmd":"setAchievement","field":"iw0","index":"31","value":0}),
    );
    packet(
        &mut state,
        json!({"cmd":"setAchievement","field":"id0","index":2,"value":1}),
    );
    packet(
        &mut state,
        json!({"cmd":"setAchievement","field":"im0","index":32,"value":1}),
    );
    assert_eq!(status(&state, 1), Status::Done);
    assert_eq!(status(&state, 3), Status::Available);
    assert_eq!(status(&state, 4), Status::WaitingForReset);
    assert_eq!(status(&state, 5), Status::Available);
    packet(
        &mut state,
        json!({"cmd":"updateQuest","iIndex":102,"iValue":36}),
    );
    assert_eq!(status(&state, 2), Status::Locked);
}

#[test]
fn turn_in_limits_use_the_inventory_tree_but_equipment_and_removal_use_the_first_stack() {
    let mut state = session();
    packet(
        &mut state,
        json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":4,"CharItemID":11,"iQty":1,"bEquip":1,"sES":"Weapon"},
            {"ItemID":4,"CharItemID":12,"iQty":5}
        ]}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests","quests":{"1":{"turnin":[{"ItemID":4,"iQty":2}]}}}),
    );
    assert_eq!(most(&state, 1), 0);
    packet(&mut state, json!({"cmd":"unequipItem","uid":7,"ItemID":4}));
    assert_eq!(most(&state, 1), 2);
    assert_eq!(state.inventory.held_quantity(4), 1);
    packet(&mut state, json!({"cmd":"turnIn","sItems":"4:2"}));
    assert_eq!(state.inventory.held_quantity(4), 5);
    packet(&mut state, json!({"cmd":"turnIn","sItems":"4:2"}));
    assert_eq!(most(&state, 1), 1);
}

#[test]
fn turn_ins_recheck_inventory_and_exclude_only_the_players_equipped_items() {
    let mut state = session();
    packet(
        &mut state,
        json!({"cmd":"initUserData","uid":7,"data":{"strQuests":"0"}}),
    );
    packet(
        &mut state,
        json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":"4","sES":"Weapon","bEquip":"1","iQty":1000},
            {"ItemID":9,"sES":"Weapon","bEquip":0,"iQty":1}
        ],"hitems":[{"ItemID":6,"iQty":5,"sType":"Floor Item"}]}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests","quests":{
            "1":{"QuestID":1,"turnin":[{"ItemID":4,"iQty":3},{"ItemID":5,"iQty":"2"}]},
            "2":{"QuestID":2,"turnin":[{"ItemID":5,"iQty":1}],"bOnce":1},
            "3":{"QuestID":3,"turnin":[{"ItemID":5,"iQty":1}],"sField":"im0","iIndex":1},
            "4":{"QuestID":4,"turnin":[]},
            "5":{"QuestID":5,"turnin":[{"ItemID":4,"iQty":0}]},
            "6":{"QuestID":6,"turnin":[{"ItemID":6,"iQty":2}]}
        }}),
    );
    packet(
        &mut state,
        json!({"cmd":"addItems","items":{"5":{"ItemID":5,"iQty":9,"bTemp":1}}}),
    );
    assert_eq!(most(&state, 1), 0);
    packet(&mut state, json!({"cmd":"unequipItem","uid":8,"ItemID":4}));
    assert_eq!(most(&state, 1), 0);
    packet(
        &mut state,
        json!({"cmd":"equipItem","uid":7,"ItemID":9,"strES":"Weapon"}),
    );
    assert_eq!(most(&state, 1), 4);
    packet(&mut state, json!({"cmd":"turnIn","sItems":"5:8"}));
    assert_eq!(most(&state, 1), 0);
    packet(
        &mut state,
        json!({"cmd":"addItems","items":{"5":{"ItemID":5,"iQty":1200,"bTemp":1}}}),
    );
    assert_eq!(most(&state, 1), 250);
    assert_eq!(most(&state, 2), 1);
    assert_eq!(most(&state, 3), 1);
    assert_eq!(most(&state, 4), 1);
    assert!(state.quests.get(QuestId(5)).is_none());
    assert_eq!(most(&state, 6), 2);
}

#[test]
fn quest_gates_follow_level_reputation_class_items_activation_and_membership() {
    let mut state = session();
    packet(
        &mut state,
        json!({"cmd":"initUserData","uid":7,"data":{
            "intLevel":"9","iUpgDays":"-1","intActivationFlag":4,"strQuests":"0"
        }}),
    );
    packet(
        &mut state,
        json!({"cmd":"loadInventoryBig","items":[{"ItemID":8,"iQty":2},{"ItemID":700,"iQty":899,"sES":"ar","sType":"Class","bEquip":1}],"factions":[{"FactionID":46,"iRep":"1000"}]}),
    );
    packet(
        &mut state,
        json!({"cmd":"getQuests","quests":{
            "1":{"QuestID":1,"iLvl":10,"FactionID":46,"iReqRep":"1100",
                 "iClass":700,"iReqCP":900,"reqd":[{"ItemID":8,"iQty":2}]},
            "2":{"QuestID":2,"bUpg":true},
            "3":{"QuestID":3,"sMeta":"EmailConfirm"},
            "4":{"QuestID":4,"iClass":999,"iReqCP":0}
        }}),
    );
    assert_eq!(status(&state, 1), Status::Locked);
    packet(&mut state, json!({"cmd":"levelUp","intLevel":10}));
    assert_eq!(status(&state, 1), Status::Locked);
    packet(
        &mut state,
        json!({"cmd":"addGoldExp","FactionID":46,"iRep":100,"bonusRep":50}),
    );
    assert_eq!(status(&state, 1), Status::Locked);
    packet(&mut state, json!({"cmd":"addGoldExp","iCP":1}));
    assert_eq!(status(&state, 1), Status::Available);
    packet(&mut state, json!({"cmd":"turnIn","sItems":"8:1"}));
    assert_eq!(status(&state, 1), Status::Locked);
    for id in 2..=4 {
        assert_eq!(status(&state, id), Status::Locked);
    }
}

#[test]
fn grouped_rewards_match_item_and_quantity_and_random_splits_evenly() {
    let mut state = session();
    packet(
        &mut state,
        json!({"cmd":"getQuests","quests":{"11":{
            "QuestID":11, "sName":"Twilly's New Staff",
            "oRewards":{
                "itemsS":{"0":{"ItemID":1027,"sName":"Twilly Twig","iStk":10,"iQty":2}},
                "itemsC":[{"ItemID":8,"sName":"Twilly Leaf","iQty":1}],
                "itemsR":{"1":{"ItemID":1027,"sName":"Twilly Twig","iStk":10,"iQty":1}},
                "itemsrand":[{"ItemID":6,"iQty":1},{"ItemID":7,"iQty":1}]
            },
            "reward":[{"ItemID":1027,"iQty":1,"iRate":"12.5","iType":1},
                      {"ItemID":1027,"iQty":2,"iRate":100,"iType":0}]
        },"12":{
            "QuestID":12,
            "oRewards":{"itemsS":[{"ItemID":1027,"sName":"Twilly Twig"}]},
            "reward":[{"ItemID":"1027","iQty":2,"iType":0},{"ItemID":600,"iQty":1,"iType":"2"}]
        }}}),
    );
    let quest = state.quests.get(QuestId(11)).unwrap();
    let rewards = quest
        .rewards
        .iter()
        .map(|r| (r.kind, r.item.item_id, r.item.quantity, r.drop_chance))
        .collect::<Vec<_>>();
    use RewardKind::*;
    assert_eq!(
        rewards,
        [
            (Guaranteed, 1027, 2, 100.),
            (Choice, 8, 1, 100.),
            (Roll, 1027, 1, 12.5),
            (Random, 6, 1, 50.),
            (Random, 7, 1, 50.)
        ]
    );
    assert!(quest.offers(ItemId(8)));
    assert!(!quest.offers(ItemId(1027)));
    let partial = state.quests.get(QuestId(12)).unwrap();
    assert_eq!(partial.rewards[0].item.quantity, 2);
    assert!(partial.offers(ItemId(600)));
}

fn send_purchase(game: &mut GameState, order: Purchase) {
    game.sent(
        &wire::encode::buy_item(
            crate::AreaId(42),
            order.item,
            order.shop,
            order.listing,
            order.quantity,
        ),
        Instant::now(),
    );
}

#[test]
fn purchases_check_both_currencies_membership_and_slots_freed_by_merges() {
    let mut game = session();
    packet(
        &mut game,
        json!({"cmd":"initUserData","uid":7,"data":{
            "intGold":"500","intCoins":30,"iUpgDays":-1,"iBagSlots":1,"strQuests":"00A"
        }}),
    );
    packet(
        &mut game,
        json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":101,"iQty":6,"iStk":99,"sType":"Resource"}
        ]}),
    );
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{
            "ShopID":"7","sName":"Mixed","items":[
                {"ShopItemID":71,"ItemID":900,"iCost":"250","bCoins":0,"iQty":1,"iStk":4},
                {"ShopItemID":72,"ItemID":901,"iCost":31,"bCoins":"1","iQty":1,"iStk":1},
                {"ShopItemID":73,"ItemID":902,"iCost":0,"bUpg":1,"iQty":1,"iStk":1},
                {"ShopItemID":74,"ItemID":903,"iCost":0,"sType":"Resource","iQty":2,"iStk":50,
                 "turnin":[{"ItemID":101,"sName":"Ore","iQty":3}]},
                {"ShopItemID":75,"ItemID":904,"iCost":0,"iQSindex":2,"iQSvalue":11},
                {"ShopItemID":76,"ItemID":905,"iCost":20,"bCoins":1,"iStk":4},
                {"ShopItemID":77,"ItemID":906,"iCost":10},
                {"ShopItemID":78,"ItemID":907,"iCost":0,"iStk":9,"TokID":101,"TokQty":2,
                 "turnin":[{"ItemID":101,"iQty":2}]},
                {"ShopItemID":79,"ItemID":908,"sES":"ar","sType":"Class","iCost":0,
                 "TokID":101,"TokQty":7},
                {"ShopItemID":80,"ItemID":909,"sES":"ar","sType":"Class","iCost":0,
                 "turnin":[{"ItemID":101,"iQty":6}]}
            ]
        }}),
    );
    let shop = game.quests.shop().unwrap();
    assert!(shop.merge);
    assert!(game.quests.shop_open(Some(ShopId(7))));
    assert_eq!(
        shop.items[3].max_buy_quantity(&game.inventory, &game.world.character),
        Some(4)
    );
    // Each copy takes two ore as a turn-in and two more as a token.
    assert_eq!(
        shop.items[7].max_buy_quantity(&game.inventory, &game.world.character),
        Some(1)
    );
    let purchase = |game: &GameState, index: usize, qty| {
        game.quests.purchase(
            &game.quests.shop().unwrap().items[index],
            qty,
            &game.inventory,
            &game.world,
        )
    };
    use PurchaseError::*;
    assert_eq!(purchase(&game, 7, 2).unwrap_err(), Ineligible);
    assert_eq!(purchase(&game, 8, 1).unwrap_err(), Ineligible);
    assert!(purchase(&game, 9, 1).is_ok());
    assert_eq!(purchase(&game, 9, 2).unwrap_err(), Ineligible);
    assert!(purchase(&game, 0, 2).is_ok());
    for (index, qty) in [(0, 3), (1, 1), (2, 1), (3, 2), (4, 1), (5, 2)] {
        assert_eq!(purchase(&game, index, qty).unwrap_err(), Ineligible);
    }
    assert!(purchase(&game, 3, 4).is_ok());
    assert_eq!(purchase(&game, 6, 1).unwrap_err(), Unsupported);
    packet(
        &mut game,
        json!({"cmd":"updateQuest","iIndex":2,"iValue":11}),
    );
    assert!(purchase(&game, 4, 1).is_ok());
    let order = purchase(&game, 5, 1).unwrap();
    send_purchase(&mut game, order);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":0,"ItemID":905}),
    );
    assert_eq!(game.world.character.coins, Some(30));
    let order = purchase(&game, 5, 1).unwrap();
    send_purchase(&mut game, order);
    for _ in 0..2 {
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":"1","iQty":1}),
        );
    }
    assert_eq!(game.world.character.coins, Some(10));
    assert_eq!(game.world.character.gold, Some(500));
    assert_eq!(purchase(&game, 5, 1).unwrap_err(), Ineligible);
    assert!(!game.quests.close_shop(Some(ShopId(8))));
    assert!(game.quests.close_shop(None));
    assert!(!game.quests.shop_open(None));
    assert_eq!(game.quests.shop().unwrap().id, ShopId(7));
}

#[test]
fn a_merge_charges_per_item_and_uses_materials_per_set() {
    for (b_coins, gold, coins, maximum, remaining) in [
        (0, 10, 100, 1, (0, 100)),
        (1, 100, 35, 3, (100, 5)),
        (0, 100, 100, 4, (60, 100)),
    ] {
        let mut game = session();
        packet(
            &mut game,
            json!({"cmd":"initUserData","uid":7,"data":{
                "iBagSlots":4,"intGold":gold,"intCoins":coins
            }}),
        );
        packet(
            &mut game,
            json!({"cmd":"loadInventoryBig","items":[
                {"ItemID":101,"sName":"Ore","iQty":6,"iStk":99}
            ]}),
        );
        packet(
            &mut game,
            json!({"cmd":"loadShop","shopinfo":{"ShopID":30,"items":[
                {"ItemID":23,"ShopItemID":4,"sName":"Bar","iCost":10,"bCoins":b_coins,
                 "iQty":2,"iStk":50,"turnin":[{"ItemID":101,"iQty":3}]}
            ]}}),
        );
        let bar = &game.quests.shop().unwrap().items[0];
        assert_eq!(
            bar.max_buy_quantity(&game.inventory, &game.world.character),
            Some(i64::from(maximum))
        );
        let buy = |qty| game.quests.purchase(bar, qty, &game.inventory, &game.world);
        assert_eq!(buy(maximum + 1).unwrap_err(), PurchaseError::Ineligible);
        let order = buy(maximum).unwrap();
        send_purchase(&mut game, order);
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":maximum}),
        );
        let character = &game.world.character;
        assert_eq!(character.gold.zip(character.coins), Some(remaining));
        assert_eq!(game.inventory.held_quantity(23), i64::from(maximum));
    }
}

#[test]
fn limited_shop_refresh_rotates_rows_and_respects_confirmed_stock() {
    use crate::ShopItemId;
    use PurchaseError::*;

    let mut game = session();
    packet(
        &mut game,
        json!({"cmd":"initUserData","uid":7,"data":{
            "intGold":100,"iUpgDays":5,"iBagSlots":4
        }}),
    );
    packet(&mut game, json!({"cmd":"loadInventoryBig","items":[]}));
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":30,"bLimited":true,"items":[
            {"ShopItemID":1,"ItemID":20,"turnin":[{"ItemID":40,"iQty":1}]},
            {"ShopItemID":2,"ItemID":21,"iCost":0,"iQtyRemain":10,"bUpg":"unknown"}
        ]}}),
    );
    assert!(game.quests.shop().unwrap().merge);
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":30,"items":[
            {"ShopItemID":3,"ItemID":22,"iCost":10,"bCoins":0,"iQtyRemain":2,"bUpg":"1","iStk":10}
        ]}}),
    );
    assert!(!game.quests.shop().unwrap().merge);
    assert_eq!(
        game.quests.shop().unwrap().items[0].shop_item_id,
        ShopItemId(2)
    );
    let buy = |game: &GameState, index: usize, qty| {
        game.quests.purchase(
            &game.quests.shop().unwrap().items[index],
            qty,
            &game.inventory,
            &game.world,
        )
    };
    assert_eq!(buy(&game, 0, 1).unwrap_err(), Unsupported);
    assert_eq!(buy(&game, 1, 3).unwrap_err(), Ineligible);
    let order = buy(&game, 1, 2).unwrap();
    send_purchase(&mut game, order);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"ItemID":20,"iQty":2}),
    );
    assert_eq!(game.world.character.gold, Some(100));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"ItemID":22,"iQty":1}),
    );
    assert_eq!(game.world.character.gold, Some(90));
    assert_eq!(buy(&game, 1, 2).unwrap_err(), Ineligible);
    let order = buy(&game, 1, 1).unwrap();
    send_purchase(&mut game, order);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":0,"bSoldOut":true}),
    );
    assert_eq!(game.world.character.gold, Some(90));
    assert_eq!(buy(&game, 1, 1).unwrap_err(), Ineligible);
}

#[test]
fn successful_login_resets_character_specific_data_and_only_self_initializes_progress() {
    let mut game = session();
    packet(
        &mut game,
        json!({"cmd":"initUserDatas","a":[
            {"uid":8,"data":{"strQuests":"0"}},{"uid":"7","data":{"strQuests":"1"}}
        ]}),
    );
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{
            "10":{"QuestID":10,"iSlot":0,"iValue":1,"bOnce":1},
            "11":{"QuestID":11,"status":"p"}
        }}),
    );
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":1,"items":[]}}),
    );
    packet(
        &mut game,
        json!({"cmd":"addFaction","faction":{"FactionID":20,"sName":"Fishing","iRep":250}}),
    );
    packet(&mut game, json!({"cmd":"loadInventoryBig","items":[]}));
    assert!(game.inventory.loaded());
    assert_eq!(status(&game, 10), Status::Done);
    assert!(game.quests.accepted(QuestId(11)));
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "1", "9", "second"]),
        Instant::now(),
    );
    assert!(!game.inventory.loaded());
    assert!(game.quests.get(QuestId(10)).is_none());
    assert!(!game.quests.accepted(QuestId(11)));
    assert!(game.quests.shop().is_none());
    assert!(game.quests.factions().is_empty());
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{
            "10":{"QuestID":10,"iSlot":0,"iValue":1,"bOnce":1}
        }}),
    );
    assert_eq!(status(&game, 10), Status::Locked);
}

#[test]
fn closing_and_replacing_a_shop_keeps_the_original_purchase_until_its_receipt() {
    let mut game = session();
    game.world.character.gold = Some(500);
    packet(&mut game, json!({"cmd":"loadInventoryBig","items":[]}));
    let shop = |id, cost| {
        json!({"cmd":"loadShop","shopinfo":{"ShopID":id,"items":[
            {"ItemID":22,"ShopItemID":3,"iCost":cost,"bCoins":0,"sName":"Ore"}
        ]}})
    };
    packet(&mut game, shop(30, 10));
    game.sent("%xt%zm%buyItem%42%22%30%3%1%", Instant::now());
    assert!(game.quests.close_shop(None));
    packet(&mut game, shop(31, 80));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 1);
    assert_eq!(game.world.character.gold, Some(490));
}

fn shop_with_two_listings() -> GameState {
    let mut game = session();
    game.world.character.gold = Some(500);
    packet(&mut game, json!({"cmd":"loadInventoryBig","items":[]}));
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":30,"items":[
            {"ItemID":22,"ShopItemID":3,"iCost":10,"bCoins":0,"sName":"Ore"},
            {"ItemID":23,"ShopItemID":4,"iCost":80,"bCoins":0,"sName":"Bar"}
        ]}}),
    );
    game
}

const ORE: &str = "%xt%zm%buyItem%42%22%30%3%1%";
const BAR: &str = "%xt%zm%buyItem%42%23%30%4%1%";

#[test]
fn a_lost_order_does_not_disable_future_purchases() {
    for unanswered in [1, 100] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        for _ in 0..unanswered {
            game.sent(ORE, now);
        }
        game.sent(BAR, now + Duration::from_secs(61));
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
        );
        assert_eq!(game.inventory.held_quantity(23), 1);
        assert_eq!(game.world.character.gold, Some(420));
    }
}

#[test]
fn a_missing_reply_does_not_leave_later_buyers_one_receipt_behind() {
    for delay in [Duration::ZERO, REPLY_TIMEOUT] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        drop(game.quests.watch_purchase());
        for i in 1..=2 {
            game.sent(ORE, now + delay * i);
            let receipt = game.quests.watch_purchase();
            packet(
                &mut game,
                json!({"cmd":"buyItem","bitSuccess":1,"ItemID":22,"CharItemID":50,"iQty":1}),
            );
            assert_eq!(receipt.result(), Some(true));
        }
        assert_eq!(game.world.character.gold, Some(480));
    }
}

#[test]
fn an_identified_late_reply_restores_fifo_for_fresh_orders() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    game.sent(ORE, now);
    game.sent(BAR, now + REPLY_TIMEOUT);
    let bar = game.quests.watch_purchase();
    packet(
        &mut game,
        json!({"cmd":"buyItem","ItemID":22,"bitSuccess":0}),
    );
    game.sent(ORE, now + REPLY_TIMEOUT);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
    );
    assert_eq!(bar.result(), Some(true));
    assert_eq!(game.world.character.gold, Some(420));
}

#[test]
fn ambiguous_receipts_cannot_extend_a_lost_order_forever() {
    for lost in 1..=3 {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        for _ in 0..lost {
            game.sent(ORE, now);
        }
        for attempt in 1..=12 {
            game.sent(
                if attempt % 2 == 1 { BAR } else { ORE },
                now + Duration::from_secs(6 * attempt),
            );
            let reply = game.quests.watch_purchase();
            packet(
                &mut game,
                json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50+attempt,"iQty":1}),
            );
            if attempt >= 10 {
                assert_eq!(
                    reply.result(),
                    Some(true),
                    "{lost} missing, attempt {attempt}"
                );
            }
        }
    }
}

#[test]
fn expiring_a_lost_order_keeps_live_alternatives_until_their_reply_timeout() {
    for (extra, retry, settled) in [
        (None, 61, false),
        (None, 62, true),
        (Some(24), 63, true),
        (Some(22), 61, false),
    ] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        game.sent(BAR, now + Duration::from_secs(57));
        let bar = game.quests.watch_purchase();
        if let Some(id) = extra {
            let wire = if id == 24 {
                "%xt%zm%buyItem%42%24%30%5%1%"
            } else {
                ORE
            };
            game.sent(wire, now + Duration::from_secs(58));
        }
        packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
        if extra == Some(24) {
            packet(
                &mut game,
                json!({"cmd":"buyItem","bitSuccess":0,"ItemID":24}),
            );
        }
        game.sent(ORE, now + Duration::from_secs(retry));
        let ore = game.quests.watch_purchase();
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
        );
        assert_eq!(bar.result(), None, "{extra:?}, {retry}");
        assert_eq!(ore.result(), settled.then_some(true), "{extra:?}, {retry}");
        assert_eq!(
            game.world.character.gold,
            Some(if settled { 490 } else { 500 })
        );
    }
}

#[test]
fn a_shared_expiry_cannot_forget_a_second_outstanding_order() {
    for prior_failure in [false, true] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        if prior_failure {
            game.sent(BAR, now + Duration::from_secs(6));
            packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
        }
        game.sent(BAR, now + Duration::from_secs(54));
        game.sent(ORE, now + Duration::from_millis(59_100));
        packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
        game.sent(BAR, now + Duration::from_millis(64_200));
        let bar = game.quests.watch_purchase();
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
        );
        assert_eq!(bar.result(), None);
        assert_eq!(game.inventory.held_quantity(23), -1);
        assert_eq!(game.world.character.gold, Some(500));
    }
}

#[test]
fn an_identical_retry_does_not_renew_or_erase_a_previous_ambiguity() {
    for (retry, settled) in [(62, false), (66, true)] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        game.sent(BAR, now + Duration::from_secs(57));
        packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
        game.sent(BAR, now + Duration::from_secs(61));
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
        );
        game.sent(ORE, now + Duration::from_secs(retry));
        let ore = game.quests.watch_purchase();
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
        );
        assert_eq!(game.inventory.held_quantity(23), 1);
        assert_eq!(ore.result(), settled.then_some(true));
        assert_eq!(
            game.world.character.gold,
            Some(if settled { 410 } else { 420 })
        );
        if !settled {
            game.sent(BAR, now + Duration::from_secs(67));
            let bar = game.quests.watch_purchase();
            packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
            assert_eq!(bar.result(), Some(false));
        }
    }
}

#[test]
fn a_partial_fill_cannot_complete_a_retry_for_a_different_amount() {
    let single = "%xt%zm%buyItem%42%22%30%3%";
    let pair = "%xt%zm%buyItem%42%22%30%3%2%";
    for (first, next) in [(single, pair), (pair, single)] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(first, now);
        drop(game.quests.watch_purchase());
        game.sent(next, now + REPLY_TIMEOUT);
        let retry = game.quests.watch_purchase();
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"ItemID":22,"CharItemID":50,"iQty":1}),
        );
        assert_eq!(retry.result(), None);
        assert_eq!(game.inventory.held_quantity(22), 1);
        assert_eq!(game.world.character.gold, Some(490));
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":0,"ItemID":22}),
        );
        assert_eq!(retry.result(), Some(false));
    }
}

#[test]
fn expiring_an_overflow_keeps_the_unsettled_purchase_ambiguous() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    game.sent(ORE, now);
    game.sent(ORE, now);
    for _ in 0..63 {
        game.sent(BAR, now + Duration::from_secs(58));
    }
    for _ in 0..64 {
        packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
    }
    game.sent(ORE, now + Duration::from_secs(60));
    let ore = game.quests.watch_purchase();
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
    );
    assert_eq!(ore.result(), None);
    assert_eq!(game.world.character.gold, Some(500));
}

#[test]
fn a_distinct_identified_order_still_settles_after_a_burst_of_raw_sends() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    for _ in 0..100 {
        game.sent(ORE, now);
    }
    game.sent(BAR, now + REPLY_TIMEOUT);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"ItemID":23,"CharItemID":51,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(23), 1);
    assert_eq!(game.world.character.gold, Some(420));
}

#[test]
fn retrying_an_unchanged_listing_still_settles_each_receipt() {
    for success in [
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1,
               "ItemID":22,"ShopItemID":3,"ShopID":30}),
    ] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        game.sent(ORE, now + REPLY_TIMEOUT);
        packet(&mut game, success);
        packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
        assert_eq!(game.inventory.held_quantity(22), 1);
        assert_eq!(game.world.character.gold, Some(490));
    }
}

#[test]
fn an_existing_character_stack_identifies_a_receipt_across_a_timeout() {
    let mut game = shop_with_two_listings();
    packet(
        &mut game,
        json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":23,"CharItemID":51,"iQty":2,"sName":"Bar"}
        ]}),
    );
    let now = Instant::now();
    game.sent(ORE, now);
    game.sent(BAR, now + REPLY_TIMEOUT);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(23), 3);
    assert_eq!(game.world.character.gold, Some(420));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 1);
    assert_eq!(game.world.character.gold, Some(410));
}

#[test]
fn a_timeout_leaves_both_orders_eligible_for_an_identified_receipt() {
    for (listing, item, remaining) in [(3, 22, 490), (4, 23, 420)] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        game.sent(ORE, now);
        game.sent(BAR, now + REPLY_TIMEOUT);
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
        );
        assert_eq!(game.inventory.held_quantity(22), -1);
        assert_eq!(game.inventory.held_quantity(23), -1);
        assert_eq!(game.world.character.gold, Some(500));
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"ShopItemID":listing,"CharItemID":51,"iQty":1}),
        );
        assert_eq!(game.inventory.held_quantity(item), 1);
        assert_eq!(game.world.character.gold, Some(remaining));
    }
}

#[test]
fn an_item_id_alone_does_not_identify_a_price_across_shops_after_timeout() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    game.sent(ORE, now);
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":31,"items":[
            {"ItemID":22,"ShopItemID":5,"iCost":80,"bCoins":0,"sName":"Ore"}
        ]}}),
    );
    game.sent("%xt%zm%buyItem%42%22%31%5%1%", now + REPLY_TIMEOUT);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"ItemID":22,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 1);
    assert_eq!(game.world.character.gold, Some(500));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"ShopID":31,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 2);
    assert_eq!(game.world.character.gold, Some(420));
}

#[test]
fn an_anonymous_failure_keeps_newer_orders_ambiguous_after_the_late_reply() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    game.sent(ORE, now);
    game.sent(BAR, now + REPLY_TIMEOUT);
    game.sent("%xt%zm%buyItem%42%24%30%5%1%", now + REPLY_TIMEOUT);
    packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":0,"ItemID":22}),
    );
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(23), -1);
    assert_eq!(game.inventory.held_quantity(24), -1);
    assert_eq!(game.world.character.gold, Some(500));
}

#[test]
fn anonymous_receipts_resume_matching_after_the_backlog_drains() {
    for unanswered in [1, 100] {
        let mut game = shop_with_two_listings();
        let now = Instant::now();
        for _ in 0..unanswered {
            game.sent(ORE, now);
        }
        game.sent(BAR, now + REPLY_TIMEOUT);
        for _ in 0..=unanswered {
            packet(
                &mut game,
                json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
            );
        }
        assert_eq!(game.inventory.held_quantity(22), -1);
        assert_eq!(game.inventory.held_quantity(23), -1);
        assert_eq!(game.world.character.gold, Some(500));

        game.sent(BAR, now + REPLY_TIMEOUT);
        packet(
            &mut game,
            json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":51,"iQty":1}),
        );
        assert_eq!(game.inventory.held_quantity(22), -1);
        assert_eq!(game.inventory.held_quantity(23), 1);
        assert_eq!(game.world.character.gold, Some(420));
    }
}

#[test]
fn sparse_receipts_consume_sent_orders_in_order_and_named_replies_can_arrive_first() {
    let mut game = shop_with_two_listings();
    let now = Instant::now();
    game.sent(ORE, now);
    game.sent(BAR, now);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 1);
    assert_eq!(game.world.character.gold, Some(490));
    packet(&mut game, json!({"cmd":"buyItem","bitSuccess":0}));
    game.sent(ORE, now);
    game.sent(BAR, now);
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":0,"ItemID":23}),
    );
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
    );
    assert_eq!(game.inventory.held_quantity(22), 2);
    assert_eq!(game.inventory.held_quantity(23), -1);
    assert_eq!(game.world.character.gold, Some(480));
}

#[test]
fn a_raw_order_provides_the_item_id_when_both_listing_and_receipt_lack_it() {
    let mut game = session();
    packet(&mut game, json!({"cmd":"loadInventoryBig","items":[]}));
    game.sent("%xt%zm%buyItem%42%22%30%3%2%", Instant::now());
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":2}),
    );
    assert_eq!(game.inventory.held_quantity(22), 2);
}
