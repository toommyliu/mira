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
        assert_eq!(
            text_json(&state, "flash.getGameObject", json!([path]))[0]["sName"],
            first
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
