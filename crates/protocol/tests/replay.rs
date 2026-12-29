use mira_protocol::{Boost, ItemPool, MonMapId, QuestStatus, State, Update, World, wire::parse};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn apply(w: &mut World, data: Value) -> Update {
    let msg = json!({"b":{"o":data},"t":"xt"}).to_string();
    w.apply(&parse(&msg).unwrap(), Instant::now()).unwrap()
}

fn play() -> World {
    let mut world = World::new(9, "Walker");
    for line in include_str!("fixtures/room.txt").lines() {
        world.apply(&parse(line).unwrap(), Instant::now()).unwrap();
    }
    world
}

#[test]
fn packet_replay_enters_before_the_map_and_revives_without_a_max_hp_field() {
    let mut world = World::new(9, "Walker");
    let now = Instant::now();
    let mut deaths = Vec::new();
    for (i, line) in include_str!("fixtures/room.txt").lines().enumerate() {
        match world.apply(&parse(line).unwrap(), now).unwrap() {
            Update::Area => {
                assert_eq!(i, 0);
                assert_eq!(world.room.map_name(), "forest");
                assert_eq!(world.me.cell, "Enter");
                assert!(world.room.map.is_none());
                assert!(world.room.locked("Boss"));
            }
            Update::Ready => assert_eq!(i, 4),
            Update::Combat(tick) => deaths.extend(tick.deaths()),
            _ => {}
        }
    }
    assert!(world.ready);
    assert_eq!(world.me.mp, 70.);
    assert_eq!(world.player("ally").unwrap().position.unwrap().y, 371.);
    assert_eq!(world.player("Ally").unwrap().cell, "Enter");
    assert_eq!(world.skills[1].max_targets, 3);
    assert_eq!(world.haste, 0.25);
    assert_eq!(deaths, [MonMapId(5)]);
    let monster = world.room.monster(MonMapId(5)).unwrap();
    assert!(monster.available);
    assert_eq!(monster.hp, 271.);
    assert_eq!(monster.state, Some(State::Idle));
    assert!(monster.auras.is_empty());
    assert_eq!(world.me.auras.len(), 1);
    assert_eq!(world.me.auras[0].stack, 2);
    assert!(!world.room.locked("Boss"));
    assert_eq!(
        (world.gold, world.xp, world.factions[0].rank),
        (1020, 300, 3)
    );
    assert_eq!(
        world.boosts[Boost::Xp as usize],
        Some(now + Duration::from_secs(300))
    );
    apply(&mut world, json!({"cmd":"xpboost","op":"-"}));
    assert_eq!(world.boosts[Boost::Xp as usize], None);
    let sword = &world.inventory.items[0];
    assert!(sword.worn && sword.slot().is_costume());
    assert_eq!(sword.boosts[0].percent, 20);
    let house = &world.inventory.house[0];
    assert!(!house.worn && !house.slot().needs_enhancement());
    assert_eq!(world.inventory.used(ItemPool::Misc), 1);
}

#[test]
fn both_item_shapes_accumulate_temporary_quantities_and_apply_totals_only_to_owned_stacks() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"addItems","items":{"601":{"sName":"Sap","bTemp":1,"iQty":3,"iQtyNow":100}}}),
    );
    apply(
        &mut w,
        json!({"cmd":"addItems","items":[{"ItemID":601,"iQty":4,"iQtyNow":1},{"ItemID":402,"CharItemID":10002,"iQty":4,"iQtyNow":19}]}),
    );
    assert_eq!(w.inventory.quantity(601), 7);
    assert_eq!(w.inventory.quantity(402), 19);
    apply(&mut w, json!({"cmd":"turnIn","sItems":"601:2,402:6"}));
    assert_eq!(w.inventory.quantity(601), 5);
    assert_eq!(w.inventory.quantity(402), 13);
    apply(
        &mut w,
        json!({"cmd":"dropItem","items":{"604":{"sName":"Crystal","iQty":3,"iStk":20}}}),
    );
    apply(
        &mut w,
        json!({"cmd":"dropItem","items":[{"ItemID":605,"sName":"Gold Pin"}]}),
    );
    apply(&mut w, json!({"cmd":"getDrop","bSuccess":0,"ItemID":605}));
    apply(
        &mut w,
        json!({"cmd":"getDrop","bSuccess":"1","ItemID":"604","CharItemID":671}),
    );
    assert_eq!(w.inventory.drops.len(), 1);
    assert_eq!(w.inventory.quantity(604), 3);
    assert_eq!(w.inventory.items.last().unwrap().name, "Crystal");
}

#[test]
fn bank_replaces_only_the_current_http_generation_and_swaps_using_item_ids() {
    let mut w = play();
    let old = w.inventory.begin_bank_load();
    apply(
        &mut w,
        json!({"cmd":"loadBank","bitSuccess":"1","items":[{"ItemID":88,"CharItemID":0,"iQty":5}]}),
    );
    assert!(w.inventory.bank_loaded);
    assert!(!w.inventory.replace_bank(old, b"[]").unwrap());
    let stale = w.inventory.begin_bank_load();
    apply(
        &mut w,
        json!({"cmd":"bankSwapInv","invItemID":402,"bankItemID":"88","CharItemID":0}),
    );
    assert_eq!(w.inventory.quantity(88), 5);
    assert_eq!(w.inventory.bank[0].item_id, 402);
    assert!(!w.inventory.replace_bank(stale, b"[]").unwrap());
    let fresh = w.inventory.begin_bank_load();
    assert!(
        w.inventory
            .replace_bank(fresh, br#"[{"ItemID":36,"iQty":1}]"#)
            .unwrap()
    );
    assert_eq!(w.inventory.bank.len(), 1);
    assert_eq!(w.inventory.bank[0].item_id, 36);
    apply(&mut w, json!({"cmd":"bankToInv","ItemID":"36"}));
    apply(
        &mut w,
        json!({"cmd":"bankFromInv","ItemID":88,"bSuccess":0}),
    );
    assert!(w.inventory.bank.is_empty());
    assert_eq!(w.inventory.quantity(88), 5);
}

#[test]
fn healing_uses_only_living_allies_in_the_current_cell() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"ct","p":{"Ally":{"intHP":25,"intHPMax":100,"intState":1}}}),
    );
    assert_eq!(w.allies().next().unwrap().hp, 25.);
    w.place("Hall", "Spawn");
    assert_eq!(w.allies().count(), 0);
    w.place("Enter", "Spawn");
    apply(&mut w, json!({"cmd":"ct","p":{"Ally":{"intHP":0}}}));
    assert_eq!(w.allies().count(), 0);
}

#[test]
fn stacks_and_swaps_use_the_destination_pool() {
    let mut world = play();
    let bag = &mut world.inventory;
    bag.capacity = 1;
    bag.house_capacity = 1;
    assert!(!bag.has_space(401, ItemPool::Bag, 1, None));
    assert!(bag.has_space(402, ItemPool::Misc, 87, None));
    assert!(!bag.has_space(402, ItemPool::Misc, 88, None));
    assert!(!bag.has_space(400, ItemPool::Bag, 1, Some(402)));
    assert!(bag.has_space(400, ItemPool::Bag, 1, Some(401)));
    bag.capacity = 10;
    assert!(!bag.has_space(504, ItemPool::House, 1, Some(401)));
    assert!(bag.has_space(504, ItemPool::House, 1, Some(503)));
    assert!(bag.has_space(505, ItemPool::Class, 1, None));
}

#[test]
fn shop_bundles_combine_costs_and_only_an_acknowledged_purchase_changes_the_bag() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":"3","sName":"Stall","items":[
            {"ShopItemID":8,"ItemID":200,"iQty":4,"sName":"Tonic","sType":"Item","sES":"None","iStk":30,"iCost":2,
             "turnin":[{"ItemID":"402","sName":"Claw","iQty":2}],"TokID":402,"TokQty":"1"},
            {"ShopItemID":9,"ItemID":201,"sName":"Stone","sType":"Enhancement","sES":"Weapon","PatternID":2,"ItemProcID":"74","iLvl":50,"iCost":200}
        ]}}),
    );
    let shop = w.shop.as_ref().unwrap();
    let listing = shop.items[0].clone();
    assert_eq!(listing.requirements[0].quantity, 3);
    assert_eq!(listing.units(1), Some(4));
    assert_eq!(w.max_buy(&listing), 16);
    assert!(w.can_buy(&listing, 15));
    assert!(!w.can_buy(&listing, 17));
    assert!(w.can_enhance(&shop.items[1]));
    assert_eq!(shop.items[1].enhancement.unwrap().1.proc_id, 74);
    w.inventory.purchase = Some((listing.clone(), 8, false));
    apply(&mut w, json!({"cmd":"buyItem","bitSuccess":0}));
    assert!(w.inventory.purchase.is_none());
    assert_eq!(w.inventory.quantity(200), 0);
    w.inventory.purchase = Some((listing, 8, false));
    apply(&mut w, json!({"cmd":"turnIn","sItems":"402:6"}));
    apply(
        &mut w,
        json!({"cmd":"buyItem","bitSuccess":"1","ItemID":"200","CharItemID":25000,"iQty":8}),
    );
    assert_eq!(w.inventory.quantity(200), 8);
    assert_eq!(w.inventory.quantity(402), 6);
    assert_eq!(w.gold, 1004);
    apply(
        &mut w,
        json!({"cmd":"sellItem","CharItemID":"25000","iQty":2,"intAmount":2}),
    );
    assert_eq!(w.inventory.quantity(200), 6);
    assert_eq!(w.gold, 1006);
    apply(
        &mut w,
        json!({"cmd":"enhanceItemShop","ItemIDs":["401"],"EnhID":"62","EnhPID":2,"EnhLvl":"50","iCost":200}),
    );
    assert_eq!(w.inventory.items[0].enhancement.as_ref().unwrap().level, 50);
    assert_eq!(w.gold, 806);
}

#[test]
fn quest_progress_pads_holes_and_acceptance_waits_for_the_server() {
    let mut w = play();
    assert_eq!(w.progress.value(1), Some(12));
    assert!(w.progress.achievement("iw0", 31));
    apply(
        &mut w,
        json!({"cmd":"updateQuest","iIndex":"204","iValue":34}),
    );
    for slot in 200..204 {
        assert_eq!(w.progress.value(slot), Some(0));
    }
    assert_eq!(w.progress.value(204), Some(34));
    apply(
        &mut w,
        json!({"cmd":"getQuests","quests":{"77":{"sName":"Tools","turnin":[{"ItemID":402,"iQty":4}],
        "oReqd":{"402":{"sName":"Claw","iQty":1}},"iSlot":204,"iValue":35,"bOnce":1,
        "reward":[{"ItemID":90,"iRate":50,"iType":2}],"oRewards":{"itemsC":{"90":{"ItemID":90,"sName":"Prize"}}}}}}),
    );
    let q = w.quest(77).unwrap();
    assert_eq!(q.status, QuestStatus::Available);
    assert_eq!(q.requirements[0].name, "Claw");
    assert_eq!(q.rules.required[0].name, "Claw");
    assert_eq!(q.rewards[0].drop_chance, 50.);
    apply(
        &mut w,
        json!({"cmd":"acceptQuest","QuestID":77,"bSuccess":false}),
    );
    assert!(!w.accepted.contains(&77));
    apply(
        &mut w,
        json!({"cmd":"acceptQuest","QuestID":"77","bSuccess":"1"}),
    );
    assert_eq!(w.quest(77).unwrap().status, QuestStatus::InProgress);
    assert_eq!(w.turn_ins(&q), 1);
    apply(&mut w, json!({"cmd":"ccqr","QuestID":"77","bSuccess":1}));
    assert_eq!(w.quest(77).unwrap().status, QuestStatus::Done);
    assert_eq!(w.progress.value(204), Some(35));
    apply(
        &mut w,
        json!({"cmd":"getQuests","quests":{"78":{"sField":"iw0","iIndex":1},"79":{"iSlot":204,"iValue":3}}}),
    );
    for id in [78, 79] {
        apply(&mut w, json!({"cmd":"ccqr","QuestID":id,"bSuccess":true}));
    }
    let daily = w.quest(78).unwrap();
    assert_eq!(daily.status, QuestStatus::WaitingForReset);
    assert!(!w.history(&daily).completed);
    assert!(w.history(&daily).on_cooldown);
    assert_eq!(w.progress.value(204), Some(35));
}

#[test]
fn either_combat_format_updates_auras_and_a_kill_without_loot_unlocks_a_door_once() {
    let mut w = play();
    let msg = parse(include_str!("fixtures/room.txt").lines().next().unwrap()).unwrap();
    w.apply(&msg, Instant::now()).unwrap();
    assert_eq!(w.room.monsters[0].level, 16.);
    w.room.target = Some(MonMapId(5));
    apply(
        &mut w,
        json!({"cmd":"cb","a":[{"cmd":"aura+","tInf":"m:5,p:9","auras":[{"nam":"Ward","stk":2,"icon":"rune","persist":true}]}]}),
    );
    apply(
        &mut w,
        json!({"cmd":"aura=","tInf":"p:9","aura":{"nam":"Ward","stk":4}}),
    );
    apply(
        &mut w,
        json!({"cmd":"aura=","tInf":"p:9","aura":{"nam":"Ward","stk":null}}),
    );
    apply(
        &mut w,
        json!({"cmd":"ct","a":[{"cmd":"aura*","tInf":"m:5","aura":{"nam":"Stun"}}]}),
    );
    assert_eq!(w.room.monsters[0].auras.len(), 1);
    apply(&mut w, json!({"cmd":"clearAuras"}));
    assert_eq!(w.me.auras[0].stack, 4);
    assert_eq!(w.me.auras[0].icon.as_deref(), Some("rune"));
    assert_eq!(w.room.monsters[0].auras[0].stack, 2);
    apply(&mut w, json!({"cmd":"mtls","id":5,"o":{"intState":1}}));
    assert!(w.room.monsters[0].auras.is_empty());
    assert!(w.room.locked("Boss"));
    w.apply(
        &parse("%xt%mtls%32%5%intHP:0,intState:0%extra%").unwrap(),
        Instant::now(),
    )
    .unwrap();
    assert_eq!(w.room.target, None);
    assert!(!w.room.locked("Boss"));
    apply(&mut w, json!({"cmd":"ct","m":{"5":{"intHP":0}}}));
    assert_eq!(w.room.kills, 1);
    apply(&mut w, json!({"cmd":"ct","m":{"5":{"intState":2}}}));
    let m = &w.room.monsters[0];
    assert_eq!(m.hp, 271.);
    assert!(m.available);
    assert_eq!(m.state, Some(State::Combat));
    apply(
        &mut w,
        json!({"cmd":"ct","m":{"5":{"intHP":0,"intState":1}}}),
    );
    assert!(!w.room.monsters[0].available);
    assert_eq!(w.room.kills, 2);
}

#[test]
fn an_offered_drop_keeps_its_metadata_across_a_transfer() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"dropItem","items":{"77":{"sType":"Cape","sName":"Mantle"}}}),
    );
    apply(
        &mut w,
        json!({"cmd":"moveToArea","areaId":17,"areaName":"battleon-2"}),
    );
    apply(
        &mut w,
        json!({"cmd":"getDrop","ItemID":77,"CharItemID":910,"bSuccess":1}),
    );
    assert!(w.inventory.drops.is_empty());
    assert_eq!(w.inventory.items.last().unwrap().name, "Mantle");
    apply(&mut w, json!({"cmd":"dropItem","items":{"77":{"iQty":1}}}));
    assert_eq!(w.inventory.drops[0].name, "Mantle");
    apply(&mut w, json!({"cmd":"turnIn","sItems":"77:1"}));
    apply(&mut w, json!({"cmd":"addItems","items":{"77":{"iQty":2}}}));
    assert_eq!(w.inventory.items.last().unwrap().name, "Mantle");
    assert!(w.inventory.temp.is_empty());
}

#[test]
fn house_items_round_trip_and_ac_items_do_not_cost_bank_slots() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"loadBank","items":[{"ItemID":10,"bCoins":1}]}),
    );
    assert_eq!(w.inventory.bank_count, 2);
    apply(
        &mut w,
        json!({"cmd":"bankSwapInv","invItemID":503,"bankItemID":10}),
    );
    assert!(w.inventory.house.is_empty());
    assert_eq!(w.inventory.bank_count, 3);
    apply(&mut w, json!({"cmd":"bankToInv","ItemID":503}));
    assert_eq!(w.inventory.bank_count, 2);
    assert_eq!(w.inventory.house[0].name, "Manor");
    apply(
        &mut w,
        json!({"cmd":"sellItem","ItemID":503,"intAmount":40}),
    );
    assert!(w.inventory.house.is_empty());
}

#[test]
fn class_points_unlock_quests_and_listings_but_only_enhancements_check_level() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"loadInventoryBig","items":[{"ItemID":700,"sName":"Warrior","sType":"Class","bEquip":1,"iQty":0}]}),
    );
    apply(
        &mut w,
        json!({"cmd":"getQuests","quests":[{"QuestID":91,"iClass":700,"iReqCP":900}]}),
    );
    apply(
        &mut w,
        json!({"cmd":"loadShop","shopinfo":{"ShopID":7,"sField":"iw0","iIndex":31,"items":[
            {"ItemID":17,"ShopItemID":1,"iLvl":75,"sType":"Sword","iClass":700,"iReqCP":900},
            {"ItemID":18,"ShopItemID":2,"iLvl":75,"sType":"Enhancement","sES":"Weapon"}
        ]}}),
    );
    let items = w.shop.as_ref().unwrap().items.clone();
    assert!(!w.can_buy(&items[0], 1));
    assert_eq!(w.quest(91).unwrap().status, QuestStatus::Locked);
    apply(&mut w, json!({"cmd":"addGoldExp","iCP":900}));
    assert_eq!(w.quest(91).unwrap().status, QuestStatus::Available);
    assert!(w.can_buy(&items[0], 1));
    assert!(!w.can_enhance(&items[1]));
    apply(
        &mut w,
        json!({"cmd":"updateClass","uid":9,"sClassName":"Mage","iCP":0}),
    );
    apply(
        &mut w,
        json!({"cmd":"getQuests","quests":[{"QuestID":92,"reqd":[{"ItemID":700,"iQty":900}]}]}),
    );
    assert_eq!(w.quest(92).unwrap().status, QuestStatus::Available);
    w.shop.as_mut().unwrap().achievement = Some(("iw0".into(), 30));
    assert!(!w.can_buy(&items[0], 1));
}

#[test]
fn item_action_settings_follow_the_reference_through_a_class_change() {
    let mut w = play();
    apply(
        &mut w,
        json!({"cmd":"sAct","actions":{"active":[{"ref":"i1","cd":200}]}}),
    );
    apply(&mut w, json!({"cmd":"seia","o":{"cd":8000,"tgt":"s"}}));
    apply(
        &mut w,
        json!({"cmd":"sAct","actions":{"active":[{"ref":"aa"},{"ref":"i1","cd":200}]}}),
    );
    apply(&mut w, json!({"cmd":"seia","o":{"id":214,"range":301}}));
    assert_eq!((w.skills[1].id, w.skills[1].range), (214, 301));
    assert_eq!(w.skills[1].cooldown, 8000);
    assert_eq!(w.skills[1].target, "s");
}

#[test]
fn timed_auras_expire_without_a_removal_packet_and_refreshes_replace_the_old_deadline() {
    let mut w = play();
    let due = w.aura_deadline().unwrap();
    apply(
        &mut w,
        json!({"cmd":"aura+","tInf":"m:5,p:9,p:10","auras":[{"nam":"Root","dur":15},{"nam":"Mark","t":"p","dur":5}]}),
    );
    apply(
        &mut w,
        json!({"cmd":"aura=","tInf":"p:9","aura":{"nam":"Focus","stk":3,"dur":20}}),
    );
    w.apply(&parse("%xt%server%32%still here%").unwrap(), due)
        .unwrap();
    assert_eq!(w.me.auras.len(), 3);
    w.expire_auras(due + Duration::from_secs(7));
    assert_eq!(w.me.auras.len(), 2);
    for auras in [&w.room.monsters[0].auras, &w.player("ally").unwrap().auras] {
        assert_eq!(auras.len(), 1);
        assert_eq!(auras[0].name, "Mark");
    }
    w.expire_auras(w.aura_deadline().unwrap());
    assert_eq!(w.me.auras.len(), 1);
    assert!(w.aura_deadline().is_none());
}
