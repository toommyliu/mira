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
