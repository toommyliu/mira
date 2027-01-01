use mira_protocol::encode::*;
use mira_protocol::{
    AreaId, CharItemId, EntityId, ItemId, MapItemId, MonMapId, QuestId, ShopId, ShopItemId,
};

const ROOM: AreaId = AreaId(42);
const USER: EntityId = EntityId(101);
const ITEM: ItemId = ItemId(45739);
const STACK: CharItemId = CharItemId(7006);

#[test]
fn handshake_matches_framed_login_and_normalizes_decimal_versions() {
    let fixture = include_str!("fixtures/login.wire");
    let mut sent = fixture.lines().filter_map(|line| line.strip_prefix("> "));
    for packet in [
        version_check(),
        &login("Aster", "5.40", "example").unwrap(),
        first_join(),
        clear_ignore_list(),
    ] {
        assert_eq!(packet, format!("{}\0", sent.next().unwrap()));
    }
    assert!(
        login("Aster", "5.01", "example")
            .unwrap()
            .contains("~5.01]]>")
    );
    for bad in ["", "]]>", "\0", "\r", "\n", "~"] {
        assert_eq!(login(bad, "5.4", "token"), Err(EncodeError::Login));
        assert_eq!(login("Aster", bad, "token"), Err(EncodeError::Login));
        assert_eq!(login("Aster", "5.4", bad), Err(EncodeError::Login));
    }
    assert_eq!(login("Aster", "NaN", "token"), Err(EncodeError::Login));
}

#[test]
fn text_arguments_cannot_inject_fields_or_frames() {
    for bad in ["a%b", "a\0b"] {
        for packet in [
            goto(bad),
            transfer("Aster", bad),
            transfer(bad, "map"),
            house(bad),
            move_to_cell(ROOM, bad, "Left"),
            move_to_cell(ROOM, "Enter", bad),
            geia(ROOM, "potion", Some(bad), ITEM),
            geia(ROOM, bad, None, ITEM),
            unwear_item(ROOM, bad),
            gar(ActionId::default(), Action::Skill(bad), &[]),
        ] {
            assert_eq!(packet, Err(EncodeError::Argument));
        }
    }
}

#[test]
fn combat_wraps_after_250_and_keeps_slot_on_every_target() {
    let mut id = ActionId::default();
    let targets = [Target::Monster(MonMapId(3)), Target::Monster(MonMapId(4))];
    assert_eq!(
        gar(id, Action::Skill("aa"), &targets).unwrap(),
        "%xt%zm%gar%1%0%aa>m:3,aa>m:4%wvz%\0"
    );
    for _ in 0..250 {
        id = id.next();
    }
    assert_eq!(
        gar(id, Action::Skill("a3"), &[]).unwrap(),
        "%xt%zm%gar%1%250%a3>%wvz%\0"
    );
    assert_eq!(
        gar(id.next(), Action::Item(ITEM), &[Target::Player(USER)]).unwrap(),
        "%xt%zm%gar%1%0%i1>p:101%45739%wvz%\0"
    );
    assert_eq!(
        rest_request(),
        "%xt%zm%restRequest%1%%\0%xt%zm%emotea%1%rest%\0"
    );
}

#[test]
fn bank_checks_both_stack_ids_and_net_slot_use() {
    let full = BankSpace {
        count: 10,
        slots: 10,
    };
    let inv = BankItem {
        item: ITEM,
        stack: STACK,
        ac: false,
        equipped: false,
        is_class: false,
    };
    let bank = BankItem {
        item: ItemId(10),
        stack: CharItemId(11),
        ..inv
    };
    let unknown = BankItem {
        stack: CharItemId(0),
        ..inv
    };
    assert_eq!(bank_from_inv(ROOM, inv, full), Err(EncodeError::BankFull));
    assert_eq!(
        bank_from_inv(ROOM, BankItem { ac: true, ..inv }, full).unwrap(),
        "%xt%zm%bankFromInv%42%45739%7006%\0"
    );
    assert_eq!(
        bank_to_inv(ROOM, ITEM, STACK),
        "%xt%zm%bankToInv%42%45739%7006%\0"
    );
    assert_eq!(
        bank_swap_inv(ROOM, inv, bank, full).unwrap(),
        "%xt%zm%bankSwapInv%42%45739%7006%10%11%\0"
    );
    assert_eq!(
        bank_swap_inv(ROOM, inv, BankItem { ac: true, ..bank }, full),
        Err(EncodeError::BankFull)
    );
    assert_eq!(
        bank_swap_inv(ROOM, inv, unknown, full),
        Err(EncodeError::MissingCharItem)
    );
    assert_eq!(
        bank_swap_inv(ROOM, unknown, bank, full),
        Err(EncodeError::MissingCharItem)
    );
    for blocked in [
        BankItem {
            equipped: true,
            ..inv
        },
        BankItem {
            is_class: true,
            ..inv
        },
    ] {
        assert_eq!(
            bank_from_inv(ROOM, blocked, full),
            Err(EncodeError::NotBankable)
        );
        assert_eq!(
            bank_swap_inv(ROOM, blocked, bank, full),
            Err(EncodeError::NotBankable)
        );
    }
}

#[test]
fn purchases_use_total_units_and_removal_omits_one() {
    let listing = Listing {
        item: ITEM,
        shop: ShopId(7),
        shop_item: ShopItemId(23),
        bundle: 3,
        is_class: false,
    };
    assert_eq!(
        buy_item(ROOM, listing, 1).unwrap(),
        "%xt%zm%buyItem%42%45739%7%23%3%\0"
    );
    assert_eq!(
        buy_item(ROOM, listing, 6).unwrap(),
        "%xt%zm%buyItem%42%45739%7%23%6%\0"
    );
    assert_eq!(buy_item(ROOM, listing, 5), Err(EncodeError::Quantity));
    assert_eq!(
        buy_item(
            ROOM,
            Listing {
                bundle: 1,
                is_class: true,
                ..listing
            },
            2
        ),
        Err(EncodeError::Quantity)
    );
    assert_eq!(
        remove_item(ROOM, ITEM, STACK, 1).unwrap(),
        "%xt%zm%removeItem%42%45739%7006%\0"
    );
    assert_eq!(
        remove_item(ROOM, ITEM, STACK, 3).unwrap(),
        "%xt%zm%removeItem%42%45739%7006%3%\0"
    );
    assert_eq!(
        sell_item(ROOM, ITEM, 3, STACK).unwrap(),
        "%xt%zm%sellItem%42%45739%3%7006%\0"
    );
    assert_eq!(
        enhance_item_shop(ROOM, &[ITEM, ItemId(5)], ItemId(10), ShopId(7)).unwrap(),
        "%xt%zm%enhanceItemShop%42%45739,5%10%7%\0"
    );
}

#[test]
fn room_bound_commands_preserve_argument_order_and_separators() {
    let packets = [
        (use_item(ROOM, ITEM), "serverUseItem%42%+%45739"),
        (
            end_boost(ROOM, Boost::ClassPoints),
            "serverUseItem%42%-%cpboost",
        ),
        (
            move_to_cell(ROOM, "Enter", "Spawn").unwrap(),
            "moveToCell%42%Enter%Spawn",
        ),
        (walk(ROOM, 100, 200, 8), "mv%42%100%200%8"),
        (mtcid(ROOM, 7), "mtcid%42%7"),
        (
            retrieve_user_datas(ROOM, &[USER, EntityId(5)]).unwrap(),
            "retrieveUserDatas%42%101%5",
        ),
        (
            geia(ROOM, "potion", None, ITEM).unwrap(),
            "geia%42%potion%%45739",
        ),
        (unwear_item(ROOM, "he").unwrap(), "unwearItem%42%he"),
        (
            get_quests(ROOM, &[QuestId(3), QuestId(4)]).unwrap(),
            "getQuests%42%3%4",
        ),
        (
            try_quest_complete(ROOM, QuestId(3), None, false, 1).unwrap(),
            "tryQuestComplete%42%3%-1%false%1%wvz",
        ),
        (
            try_quest_complete(ROOM, QuestId(3), Some(ITEM), true, 2).unwrap(),
            "tryQuestComplete%42%3%45739%true%2%wvz",
        ),
        (get_map_item(ROOM, MapItemId(7)), "getMapItem%42%7"),
        (
            aggro_mon(ROOM, &[MonMapId(3), MonMapId(4)]).unwrap(),
            "aggroMon%42%3%4",
        ),
    ];
    for (packet, body) in packets {
        assert_eq!(packet, format!("%xt%zm%{body}%\0"));
    }
}
