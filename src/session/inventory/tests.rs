use serde_json::{Value as Json, json};

use super::*;
use crate::bridge::{from_json, to_json};

fn fixture() -> Inventory {
    let mut state = Inventory::default();
    state.apply(
        "initUserData",
        &json!({"data":{"iBagSlots":3,"iBankSlots":2,"iHouseSlots":4,"iUpgDays":-1,"intLevel":25}}),
    );
    state.apply("loadInventoryBig", &json!({
        "items":[
            {"ItemID":1,"CharItemID":"11","sName":" Gem ","sType":"Resource","iQty":1,"iStk":10,"custom":"kept"},
            {"ItemID":"1","CharItemID":12,"sName":"Gem","sType":"Resource","iQty":5,"iStk":10},
            {"ItemID":2,"CharItemID":13,"sName":"Mage","sType":"Class","sES":"ar","iQty":0,"bEquip":1,"iStk":1},
            {"ItemID":3,"CharItemID":14,"sName":"Gem Cap","sType":"Helm","sES":"he","bWear":0,"iQty":1,
             "sMeta":"dmgAll:1.25,undead:1.5,cp:1.3,other:2","EnhID":5,"EnhLvl":"10","EnhPatternID":7,"ProcID":1}
        ],
        "hitems":[{"ItemID":4,"CharItemID":15,"sName":"Chair","iQty":2,"sType":"Floor Item"}],
        "bankCount":1
    }));
    state.apply(
        "addItems",
        &json!({"items":{"5":{"bTemp":true,"sName":"Gem","iQty":3,"iStk":5}}}),
    );
    state
}

fn args(json: Json) -> Vec<Value> {
    let Value::List(args) = from_json(json) else {
        panic!()
    };
    args
}

fn call(state: &Inventory, callback: &str, arguments: Json) -> Value {
    read(state, callback, &args(arguments), false)
        .unwrap_or_else(|| panic!("unanswered {callback}"))
}

fn text_json(state: &Inventory, callback: &str, arguments: Json) -> Json {
    let Value::String(text) = call(state, callback, arguments) else {
        panic!()
    };
    serde_json::from_str(&text).unwrap()
}

fn act(state: &mut Inventory, callback: &str, arguments: Json) -> (Value, Option<String>) {
    let mut output = None;
    let result = action(
        state,
        AreaId(77),
        callback,
        &args(arguments),
        false,
        |packet| {
            output = Some(packet);
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    (result, output)
}

#[test]
fn known_absence_and_unavailable_data_have_different_replies() {
    let mut state = Inventory::default();
    let query = args(json!([{"itemId":23}]));
    assert_eq!(read(&state, "inventory.getItem", &query, false), None);
    state.apply("loadInventoryBig", &json!({"items":[]}));
    assert_eq!(
        read(&state, "inventory.getItem", &query, false),
        Some(Value::Null)
    );
    assert_eq!(read(&state, "bank.getItems", &[], false), None);
    for (callback, arguments, expected) in [
        (
            "flash.getGameObject",
            json!(["world.bankinfo.BankArray"]),
            "[]",
        ),
        (
            "flash.getGameObject",
            json!(["world.bankinfo.items.length"]),
            "0",
        ),
        (
            "skua.findItemsById",
            json!(["world.bankinfo.items", 0]),
            "[]",
        ),
        ("skua.findAddedItem", json!([23]), r#"{"bank":[]}"#),
    ] {
        let args = args(arguments);
        assert_eq!(read(&state, callback, &args, false), None);
        assert_eq!(
            read(&state, callback, &args, true),
            Some(Value::String(expected.into()))
        );
    }
    assert_eq!(
        act(&mut state, "bank.withdraw", json!([{"itemId":23}])),
        (Value::Bool(false), None)
    );
    assert_eq!(
        read(
            &state,
            "flash.getGameObject",
            &args(json!(["world.notInventory"])),
            false
        ),
        None
    );
    state.load_bank(&[]);
    assert_eq!(
        read(&state, "bank.getItems", &[], false),
        Some(Value::List(Vec::new()))
    );
}

#[test]
fn holdings_preserve_first_match_precedence_and_every_stack_in_list_order() {
    let mut state = fixture();
    assert_eq!(
        call(&state, "inventory.getQuantity", json!([{"name":"gem"}])),
        number(1)
    );
    assert_eq!(
        call(&state, "items.held", json!([{"name":"GEM"}])),
        from_json(json!({"itemId":5,"quantity":3,"maxStack":5}))
    );
    assert_eq!(
        call(&state, "items.locate", json!([{"name":"gem"}])),
        from_json(json!({"inventory":1,"temp":3,"house":0,"bank":-1}))
    );
    state.load_bank(&[json!({"ItemID":7,"CharItemID":17,"sName":"Gem","iQty":8})]);
    assert_eq!(
        call(&state, "items.locate", json!([{"name":"gem"}])),
        from_json(json!({"inventory":1,"temp":3,"house":0,"bank":8}))
    );
    assert_eq!(
        call(&state, "items.holdings", json!([[5, 2, 1, 4, 1, 7]])),
        from_json(json!([
            {"itemId":1,"quantity":1,"bank":false,"rank":null},
            {"itemId":1,"quantity":5,"bank":false,"rank":null},
            {"itemId":2,"quantity":1,"bank":false,"rank":1},
            {"itemId":5,"quantity":3,"bank":false,"rank":null},
            {"itemId":4,"quantity":2,"bank":false,"rank":null},
            {"itemId":7,"quantity":8,"bank":true,"rank":null},
        ]))
    );
}

#[test]
fn skua_sees_raw_rows_substring_candidates_and_all_qualifying_stacks() {
    let mut state = fixture();
    let bag = "world.myAvatar.items";
    assert_eq!(
        call(&state, "skua.hasItem", json!([" Gem ", 1, false])),
        Value::Bool(false)
    );
    let matches = text_json(&state, "skua.findItemsByName", json!([bag, "eM"]));
    assert_eq!(matches.as_array().unwrap().len(), 3);
    assert_eq!(matches[0]["custom"], "kept");
    let gems = text_json(&state, "skua.findItemsById", json!([bag, 1]));
    assert_eq!(gems.as_array().unwrap().len(), 2);
    assert_eq!(gems[1]["CharItemID"], 12);
    assert_eq!(
        text_json(&state, "skua.findAddedItem", json!([1])),
        json!({"inventory":gems})
    );
    assert_eq!(
        call(&state, "skua.hasItem", json!(["gem", 5, false])),
        Value::Bool(true)
    );
    assert_eq!(
        call(&state, "skua.hasItem", json!(["gem", 6, false])),
        Value::Bool(false)
    );
    assert_eq!(
        call(&state, "skua.hasItem", json!([" gem", 1, false])),
        Value::Bool(false)
    );
    assert_eq!(
        call(&state, "skua.hasItem", json!(["gem", 4, true])),
        Value::Bool(false)
    );
    assert_eq!(
        call(&state, "skua.hasItem", json!(["mage", 999, false])),
        Value::Bool(true)
    );
    assert_eq!(
        text_json(&state, "skua.currentClassCandidates", json!([]))[0]["iQty"],
        0
    );
    state.load_bank(&[json!({"ItemID":8,"CharItemID":81,"sName":"Axe","iQty":1})]);
    for (path, first) in [
        (bag, " Gem "),
        ("world.myAvatar.tempitems", "Gem"),
        ("world.myAvatar.houseitems", "Chair"),
        ("world.bankinfo.items", "Axe"),
    ] {
        let args = args(json!([path]));
        let Some(Value::String(rows)) = read(&state, "flash.getGameObject", &args, true) else {
            panic!("missing {path}");
        };
        assert_eq!(
            serde_json::from_str::<Json>(&rows).unwrap()[0]["sName"],
            first
        );
        assert_eq!(
            read(&state, "flash.getGameObject", &args, false),
            Some(Value::String(rows))
        );
    }
    assert_eq!(
        text_json(&state, "skua.findAddedItem", json!([5]))["temporary"][0]["iQty"],
        3
    );
    assert_eq!(
        text_json(&state, "skua.findAddedItem", json!([8]))["bank"][0]["CharItemID"],
        81
    );
}

#[test]
fn bank_awards_only_return_bank_stacks_even_when_the_bag_has_the_same_item() {
    let mut state = Inventory::default();
    state.apply(
        "loadInventoryBig",
        &json!({"items":[{"ItemID":7,"CharItemID":51,"sName":"Gem","iQty":2}]}),
    );
    let bank = args(json!(["world.bankinfo.items", 7]));
    let lookup = |state: &Inventory, lite| read(state, "skua.findItemsById", &bank, lite);
    let award = json!({"items":{"7":{"bBank":"1","CharItemID":"53","iQtyNow":12}}});
    state.apply("addItems", &award);
    assert_eq!(lookup(&state, false), None);
    assert_eq!(lookup(&state, true), Some(Value::String("[]".into())));
    assert_eq!(state.held_quantity(7), 2);

    state.load_bank(&[
        json!({"ItemID":7,"CharItemID":52,"sName":"Gem","iQty":8}),
        json!({"ItemID":7,"CharItemID":53,"sName":"Gem","iQty":11}),
        json!({"ItemID":8,"CharItemID":54,"sName":"Ore","iQty":1}),
    ]);
    state.apply("addItems", &award);
    let Some(Value::String(rows)) = lookup(&state, true) else {
        panic!("missing bank stacks");
    };
    let rows: Vec<Json> = serde_json::from_str(&rows).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["CharItemID"], 52);
    assert_eq!(rows[0]["iQty"], 8);
    assert_eq!(rows[1]["CharItemID"], "53");
    assert_eq!(rows[1]["iQty"], 12);
    assert_eq!(
        call(&state, "skua.hasItem", json!(["Gem", 4, false])),
        Value::Bool(false)
    );
}

#[test]
fn skua_reads_live_item_properties_by_item_id() {
    let mut state = fixture();
    let property = |state: &Inventory, path: &str| {
        read(state, "flash.getGameObject", &args(json!([path])), true)
    };
    assert_eq!(
        property(&state, "world.invTree.1.CharItemID"),
        Some(Value::String("12".into()))
    );
    assert_eq!(
        property(&state, "world.invTree.3.sName"),
        Some(Value::String(r#""Gem Cap""#.into()))
    );
    assert_eq!(
        property(&state, "world.invTree.3.ProcID"),
        Some(Value::String("1".into()))
    );
    state.apply("enhanceItemShop", &json!({"ItemIDs":[3],"EnhID":99}));
    assert_eq!(
        property(&state, "world.invTree.3.iEnh"),
        Some(Value::String("99".into()))
    );
    assert_eq!(
        property(&state, "world.invTree.3.ProcID"),
        Some(Value::String("null".into()))
    );
    assert_eq!(property(&state, "world.invTree.3.sName.length"), None);
    for path in [
        "world.invTree.3.sName",
        "world.invTree.3.ProcID",
        "world.myAvatar.objData.iBagSlots",
        "world.myAvatar.items.length",
    ] {
        assert_eq!(
            read(&state, "flash.getGameObject", &args(json!([path])), false),
            None
        );
    }
}

#[test]
fn only_lite_exposes_the_inventory_category_definition() {
    let state = fixture();
    let definition = |method: &str, class: &str, lite| {
        let path = format!("loaderInfo.applicationDomain.{method}");
        read(
            &state,
            "flash.callGameFunction",
            &args(json!([path, class])),
            lite,
        )
    };
    for method in ["hasDefinition", "getDefinition"] {
        assert_eq!(definition(method, "InvCat", false), None);
        assert_eq!(definition(method, "Other", true), None);
    }
    assert_eq!(
        definition("hasDefinition", "InvCat", true),
        Some(Value::from("true"))
    );
    let Some(Value::String(settings)) = definition("getDefinition", "InvCat", true) else {
        panic!("missing inventory categories");
    };
    assert_eq!(
        serde_json::from_str::<Json>(&settings).unwrap()["MISC_TYPES"],
        json!(["Item", "Note", "Quest Item", "Resource"])
    );
}

#[test]
fn item_rows_keep_enhancements_boosts_and_class_points() {
    let state = fixture();
    let mage = to_json(call(&state, "inventory.getItem", json!([{"itemId":2}])));
    assert_eq!(mage["classPoints"], 0.0);
    assert_eq!(mage["quantity"], 1.0);
    assert_eq!(mage["classRank"], 1.0);
    let cap = to_json(call(&state, "inventory.getItem", json!([{"itemId":3}])));
    assert_eq!(cap["charItemId"], 14.0);
    assert_eq!(cap["enhLevel"], 10.0);
    assert_eq!(cap["wearable"], true);
    assert_eq!(
        cap["boosts"],
        json!([
            {"kind":"damage","against":"all","percent":25.0},
            {"kind":"damage","against":"undead","percent":50.0},
            {"kind":"classPoints","percent":30.0}
        ])
    );
    let wanted = json!([{"he":{"patternId":7,"procId":1}}]);
    assert_eq!(
        call(&state, "inventory.bestEnhancedItem", wanted),
        number(3)
    );
}

#[test]
fn lite_actions_send_the_selected_stack_and_wait_for_receipts() {
    let mut state = fixture();
    state.load_bank(&[json!({"ItemID":7,"CharItemID":17,"sName":"Ore","iQty":8})]);
    for (callback, arguments, packet) in [
        (
            "bank.deposit",
            json!([{"name":"Gem"}]),
            "%xt%zm%bankFromInv%77%1%11%",
        ),
        (
            "bank.deposit",
            json!([{"name":"Chair"}]),
            "%xt%zm%bankFromInv%77%4%15%",
        ),
        (
            "bank.withdraw",
            json!([{"name":"Ore"}]),
            "%xt%zm%bankToInv%77%7%17%",
        ),
        (
            "bank.swap",
            json!([{"itemId":1},{"itemId":7}]),
            "%xt%zm%bankSwapInv%77%1%11%7%17%",
        ),
        (
            "inventory.equip",
            json!([{"name":"gem cap"}]),
            "%xt%zm%equipItem%77%3%",
        ),
        (
            "inventory.wear",
            json!([{"name":"gem cap"}]),
            "%xt%zm%wearItem%77%3%",
        ),
    ] {
        assert_eq!(
            act(&mut state, callback, arguments),
            (Value::Bool(true), Some(packet.into()))
        );
    }
    assert_eq!(state.held_quantity(1), 1);
    assert_eq!(
        act(&mut state, "bank.deposit", json!([{"itemId":2}])),
        (Value::Bool(false), None)
    );
    assert_eq!(
        act(&mut state, "inventory.unequip", json!([{"itemId":3}])),
        (Value::Bool(false), None)
    );
    state.apply("equipItem", &json!({"uid":7,"ItemID":3}));
    assert_eq!(
        act(&mut state, "inventory.unequip", json!([{"itemId":3}])),
        (Value::Bool(true), Some("%xt%zm%unequipItem%77%3%".into()))
    );
}

#[test]
fn slot_reads_and_lite_refusals_respect_the_incoming_pool_and_membership() {
    let mut state = fixture();
    state.apply(
        "initUserData",
        &json!({"data":{"iBagSlots":1,"iBankSlots":1}}),
    );
    state.load_bank(&[
        json!({"ItemID":40,"CharItemID":90,"sName":"Ash","sType":"Resource","iQty":1}),
        json!({"ItemID":41,"CharItemID":91,"sName":"Coins","sType":"Resource","iQty":1,"bCoins":1}),
    ]);
    assert_eq!(
        call(&state, "inventory.getAvailableSlots", json!(["misc"])),
        number(0)
    );
    assert_eq!(call(&state, "skua.freeSlots", json!(["misc"])), number(-1));
    assert_eq!(call(&state, "bank.getUsedSlots", json!([])), number(1));
    assert_eq!(
        act(&mut state, "bank.withdraw", json!([{"itemId":40}])),
        (Value::Bool(false), None)
    );
    assert_eq!(
        act(&mut state, "bank.swap", json!([{"itemId":1},{"itemId":41}])),
        (Value::Bool(false), None)
    );
    assert_eq!(
        act(&mut state, "bank.swap", json!([{"itemId":1},{"itemId":40}]))
            .1
            .as_deref(),
        Some("%xt%zm%bankSwapInv%77%1%11%40%90%")
    );
    let cap = json!([{"itemId":3}]);
    state.apply("enhanceItemShop", &json!({"ItemID":3,"EnhLvl":26}));
    assert_eq!(
        act(&mut state, "inventory.equip", cap.clone()),
        (Value::Bool(false), None)
    );
    assert_eq!(
        act(&mut state, "inventory.wear", cap.clone()).0,
        Value::Bool(true)
    );
    state.apply(
        "addItems",
        &json!({"items":{"3":{"bUpg":1,"CharItemID":14}}}),
    );
    assert_eq!(
        act(&mut state, "inventory.wear", cap),
        (Value::Bool(false), None)
    );
}

#[test]
fn lite_pickup_keeps_the_offer_for_a_sparse_reply_across_rejections() {
    for (callback, arguments) in [
        ("drops.reject", json!([{"itemId":50}])),
        ("skua.rejectExcept", json!(["gem"])),
    ] {
        let mut state = fixture();
        state.apply(
            "dropItem",
            &json!({"items":{"50":{"sName":"Bone Dust","sType":"Resource","iQty":5,"iStk":999}}}),
        );
        assert_eq!(
            act(&mut state, "drops.accept", json!([{"name":"bone dust"}])),
            (number(50), Some("%xt%zm%getDrop%77%50%".into()))
        );
        let expected = match callback {
            "drops.reject" => Value::Bool(false),
            _ => Value::String("true".into()),
        };
        assert_eq!(act(&mut state, callback, arguments), (expected, None));
        state.apply(
            "getDrop",
            &json!({"bSuccess":1,"ItemID":"50","CharItemID":54}),
        );
        assert_eq!(
            call(
                &state,
                "inventory.getQuantity",
                json!([{"name":"bone dust"}])
            ),
            number(5),
            "{callback}"
        );
        assert!(state.get(Drops).unwrap().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn lite_pickup_sends_only_once_for_name_and_id() {
    use mira_protocol::packet::inventory::REPLY_TIMEOUT;

    let mut state = fixture();
    state.apply(
        "dropItem",
        &json!({"items":{"50":{"sName":"Bone Dust","iQty":5}}}),
    );
    let query = json!([{"itemId":50}]);
    let failed = action(
        &mut state,
        AreaId(77),
        "drops.accept",
        &args(query.clone()),
        false,
        |_| Err(BridgeError::Stopped),
    );
    assert_eq!(failed, Some(Err(BridgeError::Stopped)));
    let accept = |state: &mut Inventory| act(state, "drops.accept", query.clone());
    let sent = (number(50), Some("%xt%zm%getDrop%77%50%".into()));
    assert_eq!(accept(&mut state), sent);
    tokio::time::advance(REPLY_TIMEOUT / 2).await;
    assert_eq!(
        act(&mut state, "drops.accept", json!([{"name":"bone dust"}])),
        (number(50), None)
    );
    let by_name = state.pickup_receipt(ItemId(50)).unwrap();
    tokio::time::advance(REPLY_TIMEOUT / 2).await;
    assert_eq!(accept(&mut state), sent);
    let retry = state.pickup_receipt(ItemId(50)).unwrap();
    let failure = json!({"ItemID":"50","bSuccess":false});
    state.apply("getDrop", &failure);
    assert_eq!(retry.result(), None);
    assert_eq!(accept(&mut state), (number(50), None));
    let joined = state.pickup_receipt(ItemId(50)).unwrap();
    state.apply("getDrop", &failure);
    assert_eq!(by_name.result(), Some(false));
    assert_eq!(retry.result(), Some(false));
    assert_eq!(joined.result(), Some(false));
    assert_eq!(accept(&mut state), sent);
}

#[test]
fn lite_pickup_does_not_cross_a_disconnect() {
    use crate::{bridge::testing::packet, session::Session};

    let session = Session::default();
    let pickup = || {
        session.publish_for_test(packet(json!({"cmd":"loadInventoryBig","items":[]})));
        session.publish_for_test(packet(
            json!({"cmd":"dropItem","items":{"50":{"sName":"Bone Dust","iQty":5}}}),
        ));
        act(
            &mut session.0.game.borrow_mut().inventory,
            "drops.accept",
            json!([{"itemId":50}]),
        )
    };
    let sent = (number(50), Some("%xt%zm%getDrop%77%50%".into()));
    assert_eq!(pickup(), sent);
    session.publish_for_test(crate::session::tests::connection("OnConnectionLost"));
    assert_eq!(pickup(), sent);
}

#[test]
fn failed_sends_leave_consumables_alone_and_rejections_are_local() {
    let mut state = fixture();
    state.apply("addItems", &json!({"items":{
        "10":{"sType":"Item","sName":"Scroll","sLink":"scroll","sMeta":"42","iQty":2,"CharItemID":110},
        "11":{"sType":"ServerUse","sName":"Gold Boost","sLink":"gboost::1","iQty":1,"CharItemID":111}
    }}));
    let scroll = json!([{"itemId":10}]);
    let failed = action(
        &mut state,
        AreaId(77),
        "inventory.equip",
        &args(scroll.clone()),
        true,
        |_| Err(BridgeError::Stopped),
    );
    assert_eq!(failed, Some(Err(BridgeError::Stopped)));
    assert_eq!(
        call(&state, "inventory.isEquipped", scroll.clone()),
        Value::Bool(false)
    );
    assert_eq!(
        act(&mut state, "inventory.equip", scroll.clone()),
        (
            Value::Bool(true),
            Some("%xt%zm%geia%77%scroll%42%10%".into())
        )
    );
    assert_eq!(
        call(&state, "inventory.isEquipped", scroll.clone()),
        Value::Bool(true)
    );
    assert_eq!(
        act(&mut state, "inventory.unequip", scroll.clone()),
        (Value::Bool(true), None)
    );
    assert_eq!(
        call(&state, "inventory.isEquipped", scroll),
        Value::Bool(false)
    );
    assert_eq!(
        act(&mut state, "inventory.use", json!([{"itemId":11}])),
        (
            Value::Bool(true),
            Some("%xt%zm%serverUseItem%77%+%11%".into())
        )
    );
    state.apply(
        "dropItem",
        &json!({"items":{"12":{"sName":"Prize","iQty":3},"14":{"sName":"Dust","iQty":1}}}),
    );
    assert_eq!(
        call(&state, "drops.contains", json!([null, 3])),
        Value::Bool(true)
    );
    assert_eq!(
        act(&mut state, "drops.accept", json!([{"name":"prize"}])),
        (number(0), None)
    );
    state.apply("turnIn", &json!({"sItems":"11:1"}));
    assert_eq!(
        act(&mut state, "drops.accept", json!([{"name":"prize"}])),
        (number(12), Some("%xt%zm%getDrop%77%12%".into()))
    );
    assert_eq!(
        act(&mut state, "drops.reject", json!([{"itemId":14}])),
        (Value::Bool(true), None)
    );
    state.apply(
        "dropItem",
        &json!({"items":{"16":{"sName":"Extra","iQty":1}}}),
    );
    observe_local(
        &mut state,
        "skua.rejectExcept",
        &args(json!(["prize"])),
        &Value::String("true".into()),
    );
    assert_eq!(
        call(&state, "skua.dropReady", json!(["Extra", false])),
        Value::Bool(true)
    );
    assert_eq!(
        call(&state, "skua.dropReady", json!([12, true])),
        Value::Bool(true)
    );
    state.apply("getDrop", &json!({"ItemID":12,"bSuccess":0}));
    observe_local(
        &mut state,
        "drops.reject",
        &args(json!([{"itemId":12}])),
        &Value::Bool(true),
    );
    assert_eq!(
        call(&state, "drops.contains", json!([null, 1])),
        Value::Bool(false)
    );
}
