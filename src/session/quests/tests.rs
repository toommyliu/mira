use std::time::Instant;

use mira_protocol::state::GameState;
use mira_protocol::state::inventory::Place;
use serde_json::Value as Json;

use super::*;

fn packet(game: &mut GameState, body: Json) {
    game.apply(body["cmd"].as_str().unwrap(), &body, Instant::now());
}

fn ready() -> GameState {
    let mut game = GameState::default();
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "1", "7", "Hero"]),
        Instant::now(),
    );
    packet(
        &mut game,
        json!({"cmd":"initUserData","uid":"7","data":{
            "intLevel":50,"intState":1,"intGold":500,"intCoins":10,"iUpgDays":-1,"iBagSlots":3,
            "strQuests":"00A","id0":0
        }}),
    );
    packet(
        &mut game,
        json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":101,"CharItemID":5001,"sName":"Potion","iQty":5,"iStk":99}
        ]}),
    );
    game
}

fn args(json: Json) -> Vec<Value> {
    let Value::List(args) = from_json(json) else {
        panic!()
    };
    args
}

fn query(game: &GameState, callback: &str, values: Json, lite: bool) -> Option<Value> {
    read(
        &game.quests,
        callback,
        &args(values),
        lite,
        &game.inventory,
        &game.world,
    )
}

fn execute(game: &mut GameState, callback: &str, values: Json, expected: Option<&str>) -> Value {
    let mut sent = None;
    let result = action(
        &mut game.quests,
        AreaId(42),
        callback,
        &args(values),
        &game.inventory,
        &game.world,
        |packet| {
            sent = Some(packet);
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(sent.as_deref(), expected);
    if let Some(packet) = sent {
        game.sent(&packet, Instant::now());
    }
    result
}

#[test]
fn quest_callbacks_preserve_batch_order_and_require_confirmed_acceptance() {
    let mut game = ready();
    for args in [
        json!(["world.getAchievement", null, 0]),
        json!(["world.getAchievement", "im0", 32]),
    ] {
        assert_eq!(
            query(&game, "flash.callGameFunction", args, true),
            Some(Value::String("-1".into()))
        );
    }
    assert_eq!(
        query(&game, "quests.isInProgress", json!([0]), true),
        Some(Value::Bool(false))
    );
    assert_eq!(
        execute(&mut game, "quests.complete", json!([0, 1, 0]), None),
        Value::Bool(false)
    );
    assert_eq!(
        execute(
            &mut game,
            "quests.load",
            json!(["30,31", false]),
            Some("%xt%zm%getQuests%42%30%31%")
        ),
        Value::from("sent")
    );
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{
            "30":{"QuestID":"30","sName":"Potion Run","turnin":[{"ItemID":101,"iQty":"2"}],
                "oItems":{"101":{"sName":"Potion"}},
                "oRewards":{"itemsC":{"0":{"ItemID":600,"sName":"Sword","iQty":1,"iStk":1}}},
                "reward":[{"ItemID":600,"iQty":1,"iRate":"100","iType":2}]},
            "31":{"QuestID":31,"sName":"Later","iLvl":51}
        }}),
    );
    assert_eq!(
        query(&game, "quests.getPresence", json!([[30, 99, 30]]), true),
        Some(from_json(json!([true, false, true])))
    );
    assert_eq!(
        query(&game, "quests.getPresence", json!([[30, 31]]), false),
        Some(from_json(json!([true, true])))
    );
    for (check, expected) in [
        ([30, 32, 2], true),
        ([40, 45, 2], false),
        ([40, 45, 1], true),
    ] {
        assert_eq!(
            query(&game, "skua.questRangeReady", json!(check), true),
            Some(Value::Bool(expected))
        );
    }
    assert_eq!(
        query(&game, "skua.questReady", json!([30, true]), true),
        Some(Value::Bool(false))
    );
    assert_eq!(
        query(
            &game,
            "quests.getDropNames",
            json!([[30], true, true]),
            false
        ),
        Some(from_json(json!(["Sword", "Potion"])))
    );
    assert_eq!(
        query(&game, "quests.getEligibility", json!([[99, 31, 30]]), true),
        Some(from_json(
            json!([{"id":99,"action":"load"},{"id":30,"action":"accept"}])
        ))
    );
    assert_eq!(
        execute(&mut game, "quests.accept", json!([31]), None),
        Value::Bool(false)
    );
    assert_eq!(
        execute(
            &mut game,
            "quests.accept",
            json!([30]),
            Some("%xt%zm%acceptQuest%42%30%")
        ),
        Value::Bool(true)
    );
    assert_eq!(
        query(&game, "quests.isInProgress", json!([30]), true),
        Some(Value::Bool(false))
    );
    packet(
        &mut game,
        json!({"cmd":"acceptQuest","QuestID":30,"bSuccess":1}),
    );
    assert_eq!(
        query(&game, "quests.isInProgress", json!([30]), false),
        None
    );
    assert_eq!(
        query(&game, "quests.getEligibility", json!([[30]]), true),
        Some(from_json(
            json!([{"id":30,"action":"complete","needsChoice":true}])
        ))
    );
    let row = from_json(json!({
        "id":30,"name":"Potion Run","status":"inProgress","cadence":"none","once":false,
        "slot":null,"value":null,
        "requirements":[{"itemId":101,"name":"Potion","quantity":2}],
        "rewards":[{"itemId":600,"name":"Sword","quantity":1,"maxStack":1,"kind":"choice","dropChance":100}]
    }));
    assert_eq!(
        query(&game, "quests.get", json!([30]), true),
        Some(row.clone())
    );
    assert_eq!(
        query(&game, "quests.getAccepted", json!([]), true),
        Some(Value::List(vec![row]))
    );
    assert_eq!(
        execute(&mut game, "quests.completeMax", json!([30, -1]), None),
        Value::from("blocked")
    );
    assert_eq!(
        execute(&mut game, "quests.complete", json!([30, 3, 600]), None),
        Value::Bool(false)
    );
    assert_eq!(
        execute(
            &mut game,
            "quests.completeMax",
            json!([30, 600]),
            Some("%xt%zm%tryQuestComplete%42%30%600%false%2%wvz%")
        ),
        Value::from("sent")
    );
    packet(&mut game, json!({"cmd":"ccqr","QuestID":30,"bSuccess":0}));
    packet(&mut game, json!({"cmd":"turnIn","sItems":"101:4"}));
    assert_eq!(
        execute(&mut game, "quests.completeMax", json!([30, 600]), None),
        Value::from("ineligible")
    );
    assert_eq!(
        execute(&mut game, "quests.abandon", json!([30]), None),
        Value::Bool(true)
    );
    assert_eq!(
        query(&game, "quests.getAccepted", json!([]), true),
        Some(Value::List(vec![]))
    );
    packet(&mut game, json!({"cmd":"ct","p":{"Hero":{"intState":0}}}));
    assert_eq!(
        query(&game, "skua.questReady", json!([30, true]), true),
        Some(Value::Bool(true))
    );
    assert_eq!(
        query(&game, "skua.questRangeReady", json!([40, 45, 2]), true),
        Some(Value::Bool(true))
    );
}

#[test]
fn skua_reads_the_item_limit_as_json_text_only_in_lite() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"addItems","items":{"102":{"ItemID":102,"bTemp":1,"iQty":900}}}),
    );
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{
            "30":{"turnin":[{"ItemID":102,"iQty":1},{"ItemID":101,"iQty":2}]},
            "31":{"turnin":[{"ItemID":102,"iQty":2}]},
            "32":{"turnin":[]},
            "33":{"turnin":[{"ItemID":101,"iQty":1}],"bOnce":1},
            "34":{"turnin":[{"ItemID":101,"iQty":1}],"sField":"daily","iIndex":1}
        }}),
    );
    let maximum = |game: &GameState, id: i32, lite| {
        query(
            game,
            "flash.callGameFunction",
            json!(["world.maximumQuestTurnIns", id]),
            lite,
        )
    };
    assert_eq!(maximum(&game, 30, false), None);
    for (id, expected) in [
        (30, "2"),
        (31, "250"),
        (32, "-1"),
        (33, "5"),
        (34, "5"),
        (99, "0"),
    ] {
        assert_eq!(maximum(&game, id, true), Some(Value::from(expected)));
    }
    for id in [33, 34] {
        let quest = game.quests.get(QuestId(id)).unwrap();
        assert_eq!(game.quests.max_turn_ins(quest, &game.inventory), 1);
    }
    packet(
        &mut game,
        json!({"cmd":"acceptQuest","QuestID":32,"bSuccess":1}),
    );
    execute(
        &mut game,
        "flash.callGameFunction",
        json!(["world.tryQuestComplete", 32, -1, false, -1]),
        Some("%xt%zm%tryQuestComplete%42%32%-1%false%1%wvz%"),
    );
    packet(&mut game, json!({"cmd":"turnIn","sItems":"101:4"}));
    assert_eq!(maximum(&game, 30, true), Some(Value::from("0")));
}

#[test]
fn skua_turn_ins_require_acceptance_a_valid_choice_and_the_current_inventory() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{"30":{
            "turnin":[{"ItemID":101,"iQty":1}],
            "oRewards":{"itemsC":[{"ItemID":600}]}
        }}}),
    );
    let submit = |game: &mut GameState, reward, times, expected: Option<&str>| {
        let call = json!(["world.tryQuestComplete", 30, reward, false, times]);
        assert_eq!(
            execute(game, "flash.callGameFunction", call, expected),
            Value::from("null")
        );
    };
    submit(&mut game, 600, 2, None);
    packet(
        &mut game,
        json!({"cmd":"acceptQuest","QuestID":30,"bSuccess":1}),
    );
    for (reward, times) in [(-1, 2), (601, 2), (600, -1), (600, 0), (600, 6)] {
        submit(&mut game, reward, times, None);
    }
    submit(
        &mut game,
        600,
        2,
        Some("%xt%zm%tryQuestComplete%42%30%600%false%2%wvz%"),
    );
    assert!(game.quests.accepted(QuestId(30)));
    assert_eq!(game.inventory.held_quantity(101), 5);
    packet(&mut game, json!({"cmd":"turnIn","sItems":"101:5"}));
    submit(&mut game, 600, 1, None);
    packet(&mut game, json!({"cmd":"ccqr","QuestID":30,"bSuccess":1}));
    assert!(!game.quests.accepted(QuestId(30)));
}

#[test]
fn skua_abandons_locally_and_only_submits_the_supported_turn_in_shape() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{"31":{
            "status":"p","bOnce":1,"turnin":[{"ItemID":101,"iQty":1}]
        }}}),
    );
    let callback = "flash.callGameFunction";
    let disconnected = |game: &mut GameState, call| {
        action(
            &mut game.quests,
            AreaId(42),
            callback,
            &args(call),
            &game.inventory,
            &game.world,
            |_| Err(BridgeError::Stopped),
        )
    };
    for call in [
        json!(["world.tryQuestComplete", 31, -1, true, 1]),
        json!(["world.tryQuestComplete", 31, -1, false]),
        json!(["world.tryQuestComplete", 31, -1, false, 1.5]),
        json!(["world.tryQuestComplete", 31, null, false, 1]),
        json!(["world.abandonQuest", 31, 1]),
    ] {
        assert_eq!(disconnected(&mut game, call), None);
    }
    let complete = |times| json!(["world.tryQuestComplete", 31, 990, false, times]);
    assert_eq!(
        disconnected(&mut game, complete(1)),
        Some(Err(BridgeError::Stopped))
    );
    assert_eq!(
        execute(&mut game, callback, complete(2), None),
        Value::from("null")
    );
    assert_eq!(
        execute(
            &mut game,
            callback,
            complete(1),
            Some("%xt%zm%tryQuestComplete%42%31%-1%false%1%wvz%")
        ),
        Value::from("null")
    );
    assert!(game.quests.accepted(QuestId(31)));
    let abandon = json!(["world.abandonQuest", 31]);
    assert_eq!(
        execute(&mut game, callback, abandon, None),
        Value::from("null")
    );
    assert!(!game.quests.accepted(QuestId(31)));
    assert!(game.quests.get(QuestId(31)).is_some());
}

#[test]
fn local_progress_and_unselected_rewards_do_not_send_spurious_ids() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"getQuests2","quests":{
            "12":{"QuestID":12,"bOnce":1,"iSlot":2,"iValue":11},
            "13":{"QuestID":13,"iSlot":2,"iValue":12}
        }}),
    );
    assert_eq!(
        query(&game, "quests.isAvailable", json!([13]), false),
        Some(Value::Bool(false))
    );
    assert_eq!(
        execute(&mut game, "quests.fakeComplete", json!([12]), None),
        Value::Bool(true)
    );
    assert_eq!(
        query(&game, "quests.getHistory", json!([12]), true),
        Some(from_json(json!({"completed":true,"onCooldown":false})))
    );
    assert_eq!(
        query(&game, "quests.isAvailable", json!([13]), true),
        Some(Value::Bool(true))
    );
    packet(
        &mut game,
        json!({"cmd":"acceptQuest","QuestID":13,"bSuccess":"1"}),
    );
    assert_eq!(
        execute(
            &mut game,
            "quests.complete",
            json!([13, 1, 990]),
            Some("%xt%zm%tryQuestComplete%42%13%-1%false%1%wvz%")
        ),
        Value::Bool(true)
    );
    packet(&mut game, json!({"cmd":"ccqr","QuestID":13,"bSuccess":1}));
    assert_eq!(
        query(&game, "quests.isInProgress", json!([13]), true),
        Some(Value::Bool(false))
    );
    assert_eq!(
        execute(&mut game, "quests.load", json!(["12,13%14", true]), None),
        Value::from("blocked")
    );
}

#[test]
fn shop_selectors_distinguish_listings_and_send_failures_leave_the_purchase_retryable() {
    let mut game = ready();
    execute(
        &mut game,
        "shops.load",
        json!([7]),
        Some("%xt%zm%loadShop%42%7%"),
    );
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":"7","sName":"Shop","items":[
            {"ShopItemID":"70","ItemID":900,"sName":" Ore ","iStk":20,"iQty":1,"iCost":20,"bCoins":1},
            {"ShopItemID":71,"ItemID":900,"sName":"Ore","iStk":20,"iQty":1,"iCost":100,"bCoins":0},
            {"ShopItemID":72,"ItemID":901,"sName":"Unknown","iCost":100}
        ]}}),
    );
    assert_eq!(
        query(&game, "shops.isOpen", json!([7]), true),
        Some(Value::Bool(true))
    );
    assert_eq!(query(&game, "shops.isOpen", json!([7]), false), None);
    assert_eq!(
        query(&game, "shops.getItem", json!([{"itemId":900}]), false),
        query(&game, "shops.getItem", json!([{"name":"ORE"}]), true)
    );
    assert_eq!(
        query(&game, "shops.canBuyItem", json!([{"name":"Ore"},1]), true),
        Some(Value::Bool(false))
    );
    assert_eq!(
        query(
            &game,
            "shops.canBuyItem",
            json!([{"shopItemId":72},1]),
            true
        ),
        None
    );
    assert_eq!(
        action(
            &mut game.quests,
            AreaId(42),
            "shops.buy",
            &args(json!([{"shopItemId":72},1])),
            &game.inventory,
            &game.world,
            |_| panic!("an unknown currency cannot be spent")
        ),
        None
    );
    assert_eq!(
        query(
            &game,
            "shops.getMaxBuyQuantity",
            json!([{"shopItemId":71}]),
            true
        ),
        Some(Value::Number(5.))
    );
    let selection = json!([{"shopItemId":71},2]);
    let result = action(
        &mut game.quests,
        AreaId(42),
        "shops.buy",
        &args(selection.clone()),
        &game.inventory,
        &game.world,
        |_| Err(BridgeError::Stopped),
    );
    assert_eq!(result, Some(Err(BridgeError::Stopped)));
    assert_eq!(
        execute(
            &mut game,
            "shops.buy",
            selection.clone(),
            Some("%xt%zm%buyItem%42%900%7%71%2%")
        ),
        Value::Bool(true)
    );
    packet(&mut game, json!({"cmd":"warning","msg":"Try again."}));
    assert_eq!(
        execute(
            &mut game,
            "shops.buy",
            selection,
            Some("%xt%zm%buyItem%42%900%7%71%2%")
        ),
        Value::Bool(true)
    );
    game.apply(
        "warning",
        &json!(["warning", "-1", "You're casting too soon!"]),
        Instant::now(),
    );
    assert_eq!(game.world.character.gold, Some(500));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":5010,"iQty":2,"bBank":0}),
    );
    let ore = game
        .inventory
        .get(Place::Bag)
        .unwrap()
        .by_id(ItemId(900))
        .next()
        .unwrap();
    assert_eq!((ore.name(), ore.qty), ("Ore", 2));
    assert_eq!(game.world.character.gold, Some(300));
    assert_eq!(game.world.character.coins, Some(10));
    assert_eq!(
        query(
            &game,
            "shops.getMaxBuyQuantity",
            json!([{"shopItemId":71}]),
            true
        ),
        Some(Value::Number(3.))
    );
    assert_eq!(
        execute(&mut game, "shops.close", json!([0]), None),
        Value::Bool(true)
    );
    assert_eq!(
        query(&game, "shops.isOpen", json!([0]), true),
        Some(Value::Bool(false))
    );
}

#[test]
fn skua_shop_requirements_follow_the_loaded_shop_only_in_lite() {
    let mut game = ready();
    let get = |game: &GameState, path: &str, lite| {
        query(game, "flash.getGameObject", json!([path]), lite)
    };
    let requirements = [
        ("world.shopinfo.iIndex", "2"),
        ("world.shopinfo.sField", r#""id0""#),
        ("world.shopinfo.reqItems", "101"),
    ];
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{
            "ShopID":7,"sField":"id0","iIndex":"2","reqItems":"101","items":[]
        }}),
    );
    for (path, expected) in requirements {
        assert_eq!(get(&game, path, true), Some(Value::from(expected)));
        assert_eq!(get(&game, path, false), None);
    }
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":8,"items":[]}}),
    );
    for (path, _) in requirements {
        assert_eq!(get(&game, path, true), Some(Value::from("null")));
    }
    assert_eq!(get(&game, "world.shopinfo.items.0", true), None);
}

const BUY_WITH_QUANTITY: &str = "world.sendBuyItemRequestWithQuantity";

fn skua_buy(game: &mut GameState, payload: Json, expected: Option<&str>) {
    let request = json!([BUY_WITH_QUANTITY, payload]);
    assert_eq!(
        execute(game, "flash.callGameFunction", request, expected),
        Value::from("null")
    );
}

#[test]
fn skua_buys_the_selected_listing_and_settles_the_requested_quantity() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":"7","reqItems":101,"items":[
            {"ItemID":900,"ShopItemID":70,"sName":"Ore","iQty":1,"iStk":20,"iCost":20,"bCoins":1},
            {"ItemID":900,"ShopItemID":"71","sName":"Ore","iQty":1,"iStk":20,"iCost":100,"bCoins":0}
        ]}}),
    );
    let request = json!({
        "ItemID":900,"ShopItemID":"71","iQty":3,"sName":"Ore","iCost":100,"bCoins":0,
        "iSel":{"ItemID":900,"ShopItemID":"71","iQty":3,"sName":"Ore","iCost":100,"bCoins":0},
        "accept":1
    });
    assert_eq!(
        query(
            &game,
            "flash.callGameFunction",
            json!([BUY_WITH_QUANTITY, request]),
            false
        ),
        None
    );
    skua_buy(&mut game, request, Some("%xt%zm%buyItem%42%900%7%71%3%"));
    assert_eq!(game.world.character.gold, Some(500));
    packet(
        &mut game,
        json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":5010,"iQty":3,"bBank":0}),
    );
    assert_eq!(game.inventory.held_quantity(900), 3);
    assert_eq!(game.world.character.gold, Some(200));
    assert_eq!(game.world.character.coins, Some(10));
}

#[test]
fn skua_refuses_unconfirmed_mismatched_or_ineligible_purchases() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":7,"items":[
            {"ItemID":900,"ShopItemID":71,"sName":"Ore","iStk":20,"iCost":100,"bCoins":0},
            {"ItemID":901,"ShopItemID":72,"sName":"Gem","iCost":10}
        ]}}),
    );
    let selection = json!({"ItemID":"900","ShopItemID":71,"iQty":1});
    for request in [
        json!({"iSel":selection,"iQty":1}),
        json!({"accept":0,"iSel":selection,"iQty":1}),
        json!({"accept":1,"ItemID":900,"ShopItemID":71,"iQty":1}),
        json!({"accept":1,"iSel":{"ItemID":900},"iQty":1}),
        json!({"accept":1,"iSel":{"ItemID":901,"ShopItemID":71},"iQty":1}),
        json!({"accept":1,"iSel":{"ItemID":900,"ShopItemID":71,"ShopID":8},"iQty":1}),
        json!({"accept":1,"iSel":selection,"ItemID":901,"iQty":1}),
        json!({"accept":1,"iSel":selection,"ShopItemID":70,"iQty":1}),
        json!({"accept":1,"iSel":selection}),
        json!({"accept":1,"iSel":selection,"iQty":0}),
        json!({"accept":1,"iSel":selection,"iQty":-1}),
        json!({"accept":1,"iSel":selection,"iQty":1.5}),
        json!({"accept":1,"iSel":selection,"iQty":6,"iCost":0}),
    ] {
        skua_buy(&mut game, request, None);
    }
    let unpriced = json!({"accept":1,"iSel":{"ItemID":901,"ShopItemID":72},"iQty":1});
    assert_eq!(
        action(
            &mut game.quests,
            AreaId(42),
            "flash.callGameFunction",
            &args(json!([BUY_WITH_QUANTITY, unpriced])),
            &game.inventory,
            &game.world,
            |_| panic!("an unknown currency cannot be spent")
        ),
        None
    );
    let request = json!({"accept":true,"iSel":selection,"iQty":2});
    skua_buy(&mut game, Json::String(request.to_string()), None);
    skua_buy(
        &mut game,
        request.clone(),
        Some("%xt%zm%buyItem%42%900%7%71%2%"),
    );
    execute(&mut game, "shops.close", json!([7]), None);
    skua_buy(&mut game, request, None);
}

#[test]
fn buying_rechecks_the_shops_required_item_after_a_turn_in() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":7,"reqItems":101,"items":[
            {"ItemID":900,"ShopItemID":71,"iCost":0,"iStk":10}
        ]}}),
    );
    let order = json!([{"shopItemId":71},1]);
    let eligible = |game: &GameState| query(game, "shops.canBuyItem", order.clone(), true);
    assert_eq!(eligible(&game), Some(Value::Bool(true)));
    packet(&mut game, json!({"cmd":"turnIn","sItems":"101:5"}));
    assert_eq!(eligible(&game), Some(Value::Bool(false)));
    assert_eq!(
        execute(&mut game, "shops.buy", order, None),
        Value::Bool(false)
    );
}

#[test]
fn skua_requires_an_unambiguous_listing_and_current_access_to_the_shop() {
    let mut game = ready();
    let ore = json!({"ItemID":900,"ShopItemID":71,"iCost":0,"iStk":10});
    let request = json!({"accept":1,"iSel":ore,"iQty":1});
    skua_buy(&mut game, request.clone(), None);
    for shop in [
        json!({"ShopID":7,"items":[ore,ore]}),
        json!({"ShopID":7,"items":[ore],"reqItems":999}),
        json!({"ShopID":7,"items":[ore],"sField":"id0","iIndex":2}),
    ] {
        packet(&mut game, json!({"cmd":"loadShop","shopinfo":shop}));
        skua_buy(&mut game, request.clone(), None);
    }
    packet(
        &mut game,
        json!({"cmd":"setAchievement","field":"id0","index":2,"value":1}),
    );
    skua_buy(&mut game, request, Some("%xt%zm%buyItem%42%900%7%71%1%"));
}

#[test]
fn faction_rows_keep_server_order_and_share_progress_with_quest_gates() {
    let mut game = ready();
    packet(
        &mut game,
        json!({"cmd":"loadFactions","factions":[
            {"FactionID":"46","sName":" Good ","iRep":"1000","CharFactionID":"900"},
            {"FactionID":23,"sName":"Evil","iRep":302525}
        ]}),
    );
    packet(
        &mut game,
        json!({"cmd":"getQuests","quests":{"10":{"FactionID":46,"iReqRep":3600}}}),
    );
    assert_eq!(
        query(&game, "quests.isAvailable", json!([10]), true),
        Some(Value::Bool(false))
    );
    packet(
        &mut game,
        json!({"cmd":"addGoldExp","FactionID":46,"iRep":2600,"bonusRep":100}),
    );
    assert_eq!(
        query(&game, "quests.isAvailable", json!([10]), true),
        Some(Value::Bool(true))
    );
    packet(
        &mut game,
        json!({"cmd":"addFaction","faction":{"FactionID":20,"sName":"Fishing","iRep":400}}),
    );
    packet(
        &mut game,
        json!({"cmd":"CatchResult","catchResult":{"myRep":600}}),
    );
    let good = json!({"FactionID":"46","sName":" Good ","CharFactionID":"900",
        "iRep":3600,"iRank":3,"iSpillRep":0,"iRepToRank":6400});
    assert_eq!(
        query(&game, "player.getFactions", json!([]), true),
        Some(from_json(json!([
            good,
            {"FactionID":23,"sName":"Evil","iRep":302525,"iRank":10,"iSpillRep":25,"iRepToRank":0},
            {"FactionID":20,"sName":"Fishing","iRep":1000,"iRank":2,"iSpillRep":100,"iRepToRank":2700}
        ])))
    );
    for lite in [false, true] {
        assert_eq!(
            query(&game, "player.getFaction", json!([46]), lite),
            Some(from_json(good.clone()))
        );
        assert_eq!(
            query(&game, "player.getFactionRank", json!(["good"]), lite),
            Some(Value::Number(3.))
        );
        assert_eq!(
            query(&game, "player.getFactionRep", json!([20]), lite),
            Some(Value::Number(1000.))
        );
    }
    packet(&mut game, json!({"cmd":"loadFactions","factions":[]}));
    assert_eq!(
        query(&game, "player.getFaction", json!(["good"]), true),
        Some(Value::Null)
    );
    assert_eq!(
        query(&game, "player.getFactionRep", json!([46]), false),
        Some(Value::Number(0.))
    );
    assert_eq!(
        query(&game, "quests.isAvailable", json!([10]), true),
        Some(Value::Bool(false))
    );
}
