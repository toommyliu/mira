use mira_protocol::testing::object;
use serde_json::{Value as Json, json};

use crate::{
    bridge::{self, BridgeError, Event, Value, flash, from_json, skua},
    lite::testing::Game,
};

fn read(game: &Game, path: &str) -> Json {
    let text = flash::get_game_object(&game.bridge, path).unwrap().unwrap();
    serde_json::from_str(&text).unwrap()
}

fn call(game: &Game, path: &str, args: Vec<Value>) -> Json {
    let text = if args.is_empty() {
        flash::call_game_function0(&game.bridge, path)
    } else {
        flash::call_game_function(&game.bridge, path, args)
    };
    serde_json::from_str(&text.unwrap().unwrap()).unwrap()
}

#[tokio::test]
async fn purchases_use_the_selected_listing_and_the_requested_units() {
    let game = Game::new().await;
    let mut peer = game.ready(r#"[{"ItemID":5,"iQty":7}]"#).await;
    game.inject(
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[
        {"ShopItemID":13,"ItemID":32,"sName":"Shield","iStk":10,"iQty":2,"iCost":80,
         "sQuest":"Light","iQSindex":7,"iQSvalue":2,"TokID":5,"TokQty":3},
        {"ShopItemID":15,"ItemID":33,"sType":"Class","sES":"ar"}]}"#,
    )
    .await;
    let buy = |row: &Json, qty, accept| {
        let request = json!({"ItemID":99,"ShopItemID":98,"iSel":row,"iQty":qty,"accept":accept});
        assert_eq!(
            call(
                &game,
                "world.sendBuyItemRequestWithQuantity",
                vec![from_json(request)]
            ),
            Json::Null
        );
    };
    let mut shield = read(&game, "world.shopinfo.items.0");
    shield["ShopID"] = json!(99);
    assert_eq!(shield["sQuest"], "Light");
    buy(&shield, 2, 1);
    game.inject(r#""cmd":"updateQuest","iIndex":7,"iValue":2"#)
        .await;
    buy(&shield, 6, 1);
    buy(&shield, 2, 0);
    assert_eq!(read(&game, "world.lock.buyItem"), json!({"cd":1000,"ts":0}));
    buy(&shield, 4, 1);
    peer.expect("%xt%zm%buyItem%42%32%45%13%4%").await;
    peer.send(&object(
        r#""cmd":"buyItem","bitSuccess":1,"ItemID":32,"iQty":4,"CharItemID":201"#,
    ))
    .await;
    game.until(|| read(&game, "world.invTree.32.iQty") == 4)
        .await;
    assert_eq!(read(&game, "world.invTree.32.sName"), "Shield");
    let selector = from_json(json!({"shopItemId":15}));
    assert_eq!(bridge::shops::buy(&game.bridge, selector, None), Ok(true));
    peer.expect("%xt%zm%buyItem%42%33%45%15%1%").await;
    buy(&read(&game, "world.shopinfo.items.1"), 302500, 1);
    peer.expect("%xt%zm%buyItem%42%33%45%15%302500%").await;
}

#[tokio::test]
async fn overlapping_purchases_grant_and_charge_for_both_listings() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[
        {"ShopItemID":13,"ItemID":32,"iStk":10,"iCost":80},
        {"ShopItemID":15,"ItemID":33,"iCost":50}]}"#,
    )
    .await;
    let items = read(&game, "world.shopinfo.items");
    for (row, qty) in [(&items[0], 2), (&items[1], 1)] {
        call(
            &game,
            "world.sendBuyItemRequestWithQuantity",
            vec![from_json(json!({"iSel":row,"iQty":qty,"accept":true}))],
        );
    }
    peer.expect("%xt%zm%buyItem%42%32%45%13%2%").await;
    peer.expect("%xt%zm%buyItem%42%33%45%15%1%").await;
    peer.send(&object(
        r#""cmd":"buyItem","bitSuccess":1,"ItemID":32,"iQty":2,"CharItemID":201"#,
    ))
    .await;
    peer.send(&object(
        r#""cmd":"buyItem","bitSuccess":1,"ItemID":33,"iQty":1,"CharItemID":202"#,
    ))
    .await;
    game.until(|| read(&game, "world.invTree.33.iQty") == 1)
        .await;
    assert_eq!(read(&game, "world.invTree.32.iQty"), 2);
    assert_eq!(read(&game, "world.myAvatar.objData.intGold"), 290);
}

#[tokio::test]
async fn shop_limits_apply_currency_per_unit_and_materials_per_bundle() {
    let game = Game::new().await;
    let _peer = game
        .ready(r#"[{"ItemID":5,"iQty":20},{"ItemID":7,"iQty":5},{"ItemID":8,"iQty":8}]"#)
        .await;
    game.inject(
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[
        {"ShopItemID":13,"ItemID":32,"iQty":10,"iCost":100,"iStk":1000},
        {"ShopItemID":14,"ItemID":33,"iQty":3,"iCost":200,"iStk":12,
         "turnin":[{"ItemID":5,"iQty":4}],"TokID":7,"TokQty":2},
        {"ShopItemID":15,"ItemID":34,"iQty":10,"iCost":100,"iStk":1000,
         "turnin":[{"ItemID":5,"iQty":4}]},
        {"ShopItemID":16,"ItemID":35,"iQty":3,"iStk":12,"TokID":6,"TokQty":2},
        {"ShopItemID":17,"ItemID":36,"sES":"ar","TokID":6,"TokQty":2}]}"#,
    )
    .await;
    let items = read(&game, "world.shopinfo.items");
    let maximum = |row| call(&game, "world.maximumShopBuys", vec![from_json(row)]);
    assert_eq!(maximum(items[0].clone()), 5);
    assert_eq!(maximum(items[1].clone()), 2);
    game.inject(r#""cmd":"balance","intGold":5000"#).await;
    assert_eq!(maximum(items[1].clone()), 6);
    assert_eq!(maximum(items[2].clone()), 50);
    game.inject(r#""cmd":"turnIn","sItems":"5:1""#).await;
    assert_eq!(maximum(items[2].clone()), 40);

    let class =
        || bridge::shops::can_buy_item(&game.bridge, from_json(json!({"shopItemId":17})), None);
    assert_eq!(maximum(items[4].clone()), 1);
    assert_eq!(class(), Ok(false));
    game.inject(r#""cmd":"addItems","items":[{"ItemID":6,"iQty":5,"bTemp":1}]"#)
        .await;
    assert_eq!(class(), Ok(true));
    let item = || from_json(json!({"shopItemId":16}));
    assert_eq!(maximum(items[3].clone()), 6);
    assert_eq!(
        bridge::shops::get_max_buy_quantity(&game.bridge, item()),
        Ok(6)
    );
    assert_eq!(
        bridge::shops::can_buy_item(&game.bridge, item(), Some(6)),
        Ok(true)
    );

    assert_eq!(
        maximum(json!({"ItemID":8,"iStk":11,"iQty":2,"turnin":[{"ItemID":5,"iQty":1}]})),
        3
    );
    assert_eq!(
        maximum(json!({"ItemID":8,"iStk":11,"iCost":1,"bCoins":"1"})),
        0
    );
    assert_eq!(
        maximum(json!({"ItemID":9,"iStk":50,"iQty":2,"TokID":7,"TokQty":2})),
        4
    );
    assert_eq!(
        maximum(json!({"ItemID":9,"iStk":50,"turnin":[{"ItemID":99,"iQty":1}]})),
        0
    );
    assert_eq!(maximum(json!({"ItemID":9,"sES":"ar"})), 1);
    assert_eq!(maximum(json!({"ItemID":9,"iStk":300000})), 100000);
    assert_eq!(maximum(Json::Null), 0);
}

#[tokio::test]
async fn quest_turn_ins_use_held_stacks_and_preserve_signed_arguments() {
    let game = Game::new().await;
    let mut peer = game
        .ready(r#"[{"ItemID":1,"iQty":11},{"ItemID":2,"iQty":2,"bEquip":1}]"#)
        .await;
    game.inject(r#""cmd":"addItems","items":[{"ItemID":3,"iQty":501,"bTemp":1}]"#)
        .await;
    game.inject(
        r#""cmd":"getQuests","quests":[
        {"QuestID":11,"turnin":[{"ItemID":1,"iQty":2},{"ItemID":3,"iQty":150}]},
        {"QuestID":12,"turnin":[{"ItemID":2,"iQty":1}]},
        {"QuestID":13,"turnin":[{"ItemID":4,"iQty":1}]},
        {"QuestID":14},{"QuestID":15,"turnin":[{"ItemID":3,"iQty":1}]},
        {"QuestID":16,"bOnce":1,"turnin":[{"ItemID":1,"iQty":2}]}]"#,
    )
    .await;
    for (id, expected) in [
        (11, 3),
        (12, 0),
        (13, 0),
        (14, -1),
        (15, 250),
        (16, 5),
        (17, 0),
    ] {
        assert_eq!(
            call(&game, "world.maximumQuestTurnIns", vec![id.into()]),
            expected
        );
    }
    call(
        &game,
        "world.tryQuestComplete",
        vec![11.into(), (-1).into(), false.into(), 3.into()],
    );
    peer.expect("%xt%zm%tryQuestComplete%42%11%-1%false%3%wvz%")
        .await;
    call(
        &game,
        "world.tryQuestComplete",
        vec![14.into(), 7.into(), true.into(), (-1).into()],
    );
    peer.expect("%xt%zm%tryQuestComplete%42%14%7%true%-1%wvz%")
        .await;
}

#[tokio::test]
async fn quest_updates_are_visible_inline_and_delivered_once() {
    let game = Game::new().await;
    let value = || call(&game, "world.getQuestValue", vec![106.into()]);
    assert_eq!(value(), Json::Null);
    let _peer = game.ready("[]").await;
    assert_eq!(value(), -1);
    let b = &game.bridge;
    let events = b.subscribe(|e| matches!(e, Event::ExtensionResponse { .. }));
    let update = object(r#""cmd":"updateQuest","iIndex":106,"iValue":17"#);
    skua::send_client_packet(b, &update, "json").unwrap();
    assert_eq!(value(), 17);
    skua::send_client_packet(b, "%xt%server%-1%done%", "str").unwrap();
    for expected in ["updateQuest", "server"] {
        let Event::ExtensionResponse { packet } = game.serve(events.next()).await.unwrap() else {
            unreachable!()
        };
        assert_eq!(packet.command(), Some(expected));
    }
}

#[tokio::test]
async fn clearing_the_quest_tree_removes_acceptance_until_reload() {
    let game = Game::new().await;
    let _peer = game.ready("[]").await;
    let quests = r#""cmd":"getQuests","quests":[{"QuestID":7},{"QuestID":8}]"#;
    game.inject(quests).await;
    for id in [7, 8] {
        game.inject(&format!(
            r#""cmd":"acceptQuest","QuestID":{id},"bSuccess":1"#
        ))
        .await;
    }
    let b = &game.bridge;
    call(&game, "world.abandonQuest", vec![7.into()]);
    assert!(!bridge::quests::is_in_progress(b, 7).unwrap());
    assert!(bridge::quests::is_in_progress(b, 8).unwrap());
    assert_eq!(read(&game, "world.questTree.7.QuestID"), 7);
    flash::set_game_object(b, "world.questTree", from_json(json!({}))).unwrap();
    assert_eq!(read(&game, "world.questTree"), json!({}));
    assert!(!bridge::quests::is_in_progress(b, 8).unwrap());
    game.inject(quests).await;
    assert_eq!(read(&game, "world.questTree.8.QuestID"), 8);
    assert_eq!(read(&game, "world.questTree.8.status"), Json::Null);
}

#[tokio::test]
async fn preferences_persist_and_cosmetic_writes_leave_character_data_intact() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(
        r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster",
        "intGold":45,"intCoins":8,"iCP":3600,"intAccessLevel":2,"strClassName":"Mage"}"#,
    )
    .await;
    let b = &game.bridge;
    flash::set_game_object_key(b, "world", "WALKSPEED", 19.into()).unwrap();
    skua::walk_to(b, 12, 24, 8).unwrap();
    peer.expect("%xt%zm%mv%42%12%24%19%").await;
    flash::set_game_object(b, "litePreference.data.bQuestPin", true.into()).unwrap();
    flash::set_game_object_key(
        b,
        "litePreference.data.dOptions",
        "show.names",
        false.into(),
    )
    .unwrap();
    flash::set_game_object(b, "litePreference.data.keys", from_json(json!([1, 2]))).unwrap();
    flash::set_array_object(b, "litePreference.data.keys", 1, 3.into()).unwrap();
    assert_eq!(
        read(&game, "litePreference.data"),
        json!({
            "bQuestPin":true,"dOptions":{"show.names":false},"keys":[1,3]
        })
    );
    let before = read(&game, "world.myAvatar.objData");
    assert_eq!(before["intGold"], 45);
    assert_eq!(before["iRank"], 3);
    for path in [
        "world.SCALE",
        "ui.mcFPS.visible",
        "ui.mcInterface.mcGold.strGold.text",
        "world.myAvatar.pMC.pname.ti.textColor",
        "world.myAvatar.pMC.pname.tg.textColor",
        "world.myAvatar.objData.intGold",
        "world.myAvatar.objData.intCoins",
        "world.myAvatar.objData.iRank",
        "world.myAvatar.objData.intAccessLevel",
    ] {
        flash::set_game_object(b, path, 999.into()).unwrap();
    }
    flash::set_game_object(b, "world.myAvatar.objData.strClassName", "Knight".into()).unwrap();
    flash::set_game_object_key(
        b,
        "world.myAvatar.objData.eqp",
        "co",
        from_json(json!({"ItemID":33})),
    )
    .unwrap();
    assert_eq!(read(&game, "world.myAvatar.objData"), before);
    assert_eq!(read(&game, "world.myAvatar.objData.unknown"), Json::Null);
    for path in [
        "world.toggleMonsters",
        "world.toggleQuestLog",
        "world.reloadCurrentMap",
        "world.loadMap",
        "world.myAvatar.addItem",
        "world.myAvatar.loadMovieAtES",
    ] {
        assert_eq!(call(&game, path, vec![]), Json::Null);
    }
    for path in ["openArmorCustomize", "sfc.sendXtMessage", "unknown.call"] {
        assert_eq!(
            flash::call_game_function0(b, path),
            Err(BridgeError::Unsupported("flash.callGameFunction0"))
        );
    }
    assert_eq!(
        flash::set_game_object(b, "unknown.write", 1.into()),
        Err(BridgeError::Unsupported("flash.setGameObject"))
    );
}

#[tokio::test]
async fn inventory_categories_achievements_and_character_functions_return_typed_values() {
    let game = Game::new().await;
    let _peer = game.ready("[]").await;
    game.inject(
        r#""cmd":"loadInventoryBig","items":[{"ItemID":42,"sType":"Class","iQty":3600}],
        "factions":[{"FactionID":9,"sName":"Tide","iRep":1200}]"#,
    )
    .await;
    assert_eq!(
        call(
            &game,
            "loaderInfo.applicationDomain.hasDefinition",
            vec!["InvCat".into()]
        ),
        true
    );
    assert_eq!(
        call(
            &game,
            "loaderInfo.applicationDomain.getDefinition",
            vec!["InvCat".into()]
        ),
        json!({"MISC_TYPES":["Item","Note","Quest Item","Resource"]})
    );
    assert_eq!(call(&game, "world.myAvatar.isEmailVerified", vec![]), false);
    game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","ia1":2147483648,"intActivationFlag":5}"#).await;
    assert_eq!(call(&game, "world.myAvatar.isEmailVerified", vec![]), true);
    for (field, index, expected) in [
        ("ia1", 31, 1),
        ("ia1", 30, 0),
        ("ib1", 1, -1),
        ("ia1", -1, -1),
        ("ia1", 32, -1),
    ] {
        assert_eq!(
            call(
                &game,
                "world.getAchievement",
                vec![field.into(), index.into()]
            ),
            expected
        );
    }
    for (id, expected) in [(42, 3600), (43, -1)] {
        assert_eq!(
            call(&game, "world.myAvatar.getCPByID", vec![id.into()]),
            expected
        );
    }
    for query in [9.into(), "9".into(), "Tide".into()] {
        assert_eq!(call(&game, "world.myAvatar.getRep", vec![query]), 1200);
    }
    assert_eq!(call(&game, "world.myAvatar.getRep", vec![99.into()]), 0);
}

#[tokio::test]
async fn flash_login_selects_a_server_and_movement_uses_the_session_socket() {
    let game = Game::new().await;
    call(&game, "login", vec!["Aster".into(), "a+b &c".into()]);
    game.serve(game.server.login()).await;
    game.until(|| bridge::auth::is_server_selection_shown(&game.bridge).unwrap())
        .await;
    bridge::auth::connect_to(&game.bridge, "Alpha").unwrap();
    game.serve(game.server.version()).await;
    let mut peer = game.serve(game.server.accept()).await;
    peer.login("5.4").await;
    peer.enter_area(r#""cmd":"moveToArea","areaId":42"#, "[]")
        .await;
    game.until(|| game.session.readiness() == crate::domain::Readiness::Ready)
        .await;
    call(&game, "world.goto", vec!["Sage".into()]);
    peer.expect("%xt%zm%cmd%1%goto%Sage%").await;
    call(&game, "sfc.sendString", vec!["%xt%zm%afk%1%false%".into()]);
    peer.expect("%xt%zm%afk%1%false%").await;
}

#[tokio::test]
async fn toggling_a_consumable_equips_casts_and_clears_the_item_slot() {
    let game = Game::new().await;
    let mut peer = game
        .ready(r#"[{"ItemID":6,"sType":"Item","sLink":"elixir","sMeta":"heal"}]"#)
        .await;
    game.inject(
        r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","intHP":80,"intState":1}"#,
    )
    .await;
    game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"i1","tgt":"s"}]}"#)
        .await;
    let item = || from_json(read(&game, "world.myAvatar.items.0"));
    assert_eq!(call(&game, "toggleItemEquip", vec![item()]), true);
    peer.expect("%xt%zm%geia%42%elixir%heal%6%").await;
    game.inject(r#""cmd":"seia","iRes":1,"o":{"tgt":"s","nam":"Heal"}"#)
        .await;
    let skill = read(&game, "world.actions.active.0");
    call(&game, "world.testAction", vec![from_json(skill)]);
    peer.expect("%xt%zm%gar%1%0%i1>p:101%6%wvz%").await;
    assert_eq!(call(&game, "world.toggleItemEquip", vec![item()]), true);
    assert_eq!(read(&game, "world.myAvatar.items.0.bEquip"), false);
}

#[tokio::test]
async fn party_reads_track_peers_and_leadership_until_leave_or_disband() {
    let game = Game::new().await;
    let party = || {
        json!([
            read(&game, "world.partyMembers"),
            read(&game, "world.partyOwner"),
            read(&game, "world.partyID")
        ])
    };
    assert_eq!(party(), json!([null, null, null]));
    let _peer = game.ready("[]").await;
    let solo = json!([[], "", -1]);
    game.inject(r#""cmd":"pi","pid":41,"owner":"Ivy""#).await;
    assert_eq!(party(), solo);

    game.inject(r#""cmd":"pa","pid":"41","owner":"Aster","ul":["ASTER","Halo","Ivy"]"#)
        .await;
    game.inject(r#""cmd":"pa","pid":41,"owner":"Aster","ul":["Rowan"]"#)
        .await;
    let peers = json!(["halo", "ivy", "rowan"]);
    assert_eq!(party(), json!([peers, "Aster", 41]));
    game.inject(r#""cmd":"moveToArea","areaId":43,"strMapName":"shrine""#)
        .await;
    game.inject(r#""cmd":"pp","owner":"Ivy""#).await;
    assert_eq!(party(), json!([peers, "Ivy", 41]));

    game.inject(r#""cmd":"pr","owner":"Aster","unm":"IVY","typ":"l""#)
        .await;
    assert_eq!(party(), json!([["halo", "rowan"], "Aster", 41]));
    game.inject(r#""cmd":"pr","owner":"Halo","unm":"Aster","typ":"k""#)
        .await;
    assert_eq!(party(), solo);

    game.inject(r#""cmd":"pa","pid":57,"owner":"Halo","ul":["Halo","Aster"]"#)
        .await;
    assert_eq!(party(), json!([["halo"], "Halo", 57]));
    game.inject(r#""cmd":"pc""#).await;
    assert_eq!(party(), solo);
}

#[tokio::test]
async fn haste_changes_recalculate_the_global_cooldown_from_the_last_cast() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let at = 1_800_000_000_000_i64;
    game.clock.set(at);
    assert_eq!(read(&game, "world.GCD"), Json::Null);
    let mut peer = game.ready("[]").await;
    assert_eq!(read(&game, "world.GCDTS"), 0);
    assert_eq!(read(&game, "world.GCD"), 1500);
    game.inject(r#""cmd":"uotls","unm":"aster","o":{"intState":1,"intHP":100,"intMP":50}"#)
        .await;
    game.inject(
        r#""cmd":"sAct","actions":{"active":[
            {"ref":"aa","auto":true},{"ref":"a1","tgt":"s","cd":3000},{"ref":"a2","tgt":"s","cd":4000}
        ]}"#,
    )
    .await;
    let backend = game.backend();
    assert!(backend.use_skill("1".into(), None, false).unwrap());
    peer.expect("%xt%zm%gar%1%0%a1>p:101%wvz%").await;
    game.clock.advance(400);
    game.inject(r#""cmd":"stu","sta":{"$tha":0.5}"#).await;
    game.clock.advance(600);
    assert!(backend.can_use_skill(2).unwrap());
    assert_eq!(backend.get_skill_cooldown_remaining(1), Ok(500));
    assert_eq!(read(&game, "world.GCDTS"), at);
    assert_eq!(read(&game, "world.GCD"), 750);
    assert_eq!(read(&game, "world.actions.active.1.ts"), at);

    game.inject(r#""cmd":"stu","sta":{"$tha":0}"#).await;
    assert!(!backend.can_use_skill(2).unwrap());
    assert_eq!(backend.get_skill_cooldown_remaining(2), Ok(500));
    assert_eq!(
        skua::global_cooldown_remaining(&game.bridge),
        Ok(Some("500".into()))
    );
    assert_eq!(read(&game, "world.GCD"), 1500);
    game.clock.advance(500);
    assert!(backend.can_use_skill(2).unwrap());
}
