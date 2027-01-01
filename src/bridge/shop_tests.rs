use super::{Bridge, from_json, shops};
use serde_json::json;

// Both fixtures have only class 20 at rank 10.
pub(crate) const SHOP: &str = r#"{"ShopID":45,"sField":"","bLimited":1,"items":[
    {"ShopItemID":1,"ItemID":7,"iQty":5,"iStk":12,"iQtyRemain":9},
    {"ShopItemID":2,"ItemID":8,"iQty":5,"iStk":12,"iQtyRemain":4},
    {"ShopItemID":3,"ItemID":9,"iQty":5,"iStk":4},
    {"ShopItemID":4,"ItemID":30,"iQtyRemain":0},
    {"ShopItemID":5,"ItemID":319,"sES":"ar","iQtyRemain":1},
    {"ShopItemID":6,"ItemID":2083,"sES":"ar","iQtyRemain":1},
    {"ShopItemID":7,"ItemID":407,"sES":"ar","iReqCP":302500},
    {"ShopItemID":8,"ItemID":409,"sES":"ar","iReqCP":302500}
]}"#;

pub(crate) fn check_purchases(b: &Bridge) {
    let item = |id: i32| from_json(json!({"shopItemId":id}));
    assert_eq!(shops::get_max_buy_quantity(b, item(1)), Ok(12));
    for (id, qty, expected) in [
        (1, None, true),
        (1, Some(6), false),
        (1, Some(10), false),
        (2, None, false),
        (3, None, false),
        (4, None, false),
        (5, None, true),
        (6, None, true),
        (7, None, false),
        (8, None, true),
    ] {
        assert_eq!(
            shops::can_buy_item(b, item(id), qty),
            Ok(expected),
            "listing {id} x {qty:?}"
        );
        if !expected {
            assert_eq!(shops::buy(b, item(id), qty), Ok(false));
        }
    }
    assert_eq!(shops::buy(b, item(1), None), Ok(true));
}
