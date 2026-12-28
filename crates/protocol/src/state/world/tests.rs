use std::time::{Duration, Instant};

use serde_json::json;

use super::*;

fn room(now: Instant) -> World {
    let mut world = World::default();
    world.identify(EntityId(7), "hero");
    world.apply("moveToArea", &json!({
        "areaId":"42", "areaName":"battleunderb-123", "strMapName":"battleunderb",
        "uoBranch":[
            {"entID":8, "uoName":"friend", "strUsername":"Friend", "strFrame":"r2"},
            {"entID":"7", "uoName":"hero", "strUsername":"Hero", "strFrame":"Enter",
             "strPad":"Spawn", "intState":1, "intHP":"1000", "intHPMax":1000, "intMP":80, "intMPMax":100}
        ],
        "mondef":[{"MonID":"5", "strMonName":"Skeleton Warrior", "sRace":"Undead", "iLvl":14},
                  {"MonID":6,"strMonName":"Slime","sRace":"Slime","iLvl":5,"intHPMax":200,"intMPMax":50}],
        "monmap":[{"MonMapID":2, "MonID":"5", "strFrame":"r2", "bRed":1},
                  {"MonMapID":"1", "MonID":5, "strFrame":"Enter"}],
        "monBranch":[{"MonMapID":"1", "MonID":5, "intHP":420, "intHPMax":420, "intState":"1"},
                     {"MonMapID":2, "MonID":"5", "intHP":110, "intHPMax":420, "intState":2}]
    }), now);
    world
}

#[test]
fn area_branches_join_by_id_and_replace_only_room_state() {
    let now = Instant::now();
    let mut world = room(now);
    world.apply("initUserDatas", &json!({"a":[
        {"uid":8,"data":{"intLevel":"60", "CharID":999}},
        {"uid":"7","data":{"intLevel":"99", "intGold":"18", "CharID":"123", "strClassName":"Warrior"}}
    ]}), now);
    assert_eq!(world.location(), Some(("battleunderb", "Enter", "Spawn")));
    let second = world.monster(MonMapId(2)).unwrap();
    assert!(second.aggressive);
    assert_eq!(
        (
            &*second.cell,
            &*second.definition.name,
            &*second.definition.race
        ),
        ("r2", "Skeleton Warrior", "Undead")
    );
    assert_eq!(world.player_named("FRIEND").unwrap().level, Some(60));
    assert_eq!(world.char_id(), Some(123));
    world.apply(
        "moveToArea",
        &json!({"areaId":43, "areaName":"other-map-1",
        "uoBranch":[{"entID":7,"strFrame":"a"}]}),
        now,
    );
    assert_eq!(world.area(), Some(AreaId(43)));
    assert_eq!(world.location(), Some(("other-map", "a", "Spawn")));
    assert!(world.monsters().is_empty());
    assert_eq!(world.players().count(), 1);
    assert_eq!(world.me().unwrap().level, Some(99));
    assert_eq!(world.char_id(), Some(123));
}

#[test]
fn a_landing_needs_a_real_local_cell_and_pad_and_preserves_confirmed_fields() {
    let now = Instant::now();
    let mut world = World::default();
    world.identify(EntityId(7), "hero");
    assert!(!world.has_landing());
    for branch in [
        json!([]),
        json!([{"entID":8,"strFrame":"Enter","strPad":"Spawn"}]),
        json!([{"entID":7,"strFrame":"Enter"}]),
        json!([{"entID":7,"strPad":"Spawn"}]),
        json!([{"entID":7,"strFrame":"r4","strPad":" "}]),
        json!([{"entID":7,"strFrame":"r4%Left","strPad":"Spawn"}]),
    ] {
        world.request_transfer("forest", "r4", "Left");
        world.apply(
            "moveToArea",
            &json!({"areaId":43, "areaName":"forest-1", "intType":1,"uoBranch":branch}),
            now,
        );
        assert!(!world.has_landing(), "{branch}");
    }
    world.apply(
        "moveToArea",
        &json!({"areaId":44, "areaName":"forest-2",
                "uoBranch":[{"entID":7,"strFrame":"r2","strPad":"Left"}]}),
        now,
    );
    assert!(world.has_landing());
    world.apply(
        "moveToArea",
        &json!({"areaId":45, "areaName":"forest-3","uoBranch":[{"entID":7,"strFrame":"r3"}]}),
        now,
    );
    assert!(world.has_landing());
    assert_eq!(world.location(), Some(("forest", "r3", "Left")));
    world.apply(
        "moveToArea",
        &json!({"areaId":46,"areaName":"forest-4"}),
        now,
    );
    assert!(world.has_landing());
    assert_eq!(world.location(), Some(("forest", "r3", "Left")));
    world.apply(
        "moveToArea",
        &json!({"areaId":47,"areaName":"forest-5","uoBranch":[{"entID":7,"strPad":null}]}),
        now,
    );
    assert!(!world.has_landing());
    world.apply("moveToArea", &json!({"areaId":null}), now);
    assert!(!world.has_landing());
}

#[test]
fn a_late_transfer_cannot_land_the_next_request_in_another_room() {
    let now = Instant::now();
    let mut world = room(now);
    world.request_transfer("forest-1111", "Enter", "Spawn");
    world.request_transfer("forest-2222", "r4", "Left");
    world.apply(
        "moveToArea",
        &json!({"areaId":43, "areaName":"forest-1111", "intType":0,
                "uoBranch":[{"entID":7,"strFrame":"Enter","strPad":"Spawn"}]}),
        now + Duration::from_secs(3),
    );
    assert_eq!(world.area(), Some(AreaId(43)));
    assert_eq!(world.location(), Some(("forest", "Enter", "Spawn")));

    world.apply(
        "moveToArea",
        &json!({"areaId":44,"areaName":"Forest-2222","intType":1,
                "uoBranch":[{"entID":7,"strFrame":"Enter","strPad":"Spawn"}]}),
        now + Duration::from_secs(4),
    );
    assert_eq!(world.location(), Some(("Forest", "r4", "Left")));
}

#[test]
fn a_redirect_does_not_leave_a_landing_for_a_later_visit() {
    let now = Instant::now();
    for redirect in [
        json!({"areaId":43,"areaName":"forest-3333","intType":1}),
        json!({"areaId":43,"areaName":"house-2222","strMapName":"house",
               "houseData":{"unm":"friend"},"intType":1}),
    ] {
        let mut world = room(now);
        world.request_transfer("forest-2222", "r4", "Left");
        world.apply("moveToArea", &redirect, now);
        assert!(world.here("Enter"));
        world.apply(
            "moveToArea",
            &json!({"areaId":44,"areaName":"forest-2222","intType":1,
                    "uoBranch":[{"entID":7,"strFrame":"r1","strPad":"Right"}]}),
            now,
        );
        assert_eq!(world.location(), Some(("forest", "r1", "Right")));
    }
}

#[test]
fn a_missing_room_type_keeps_the_server_landing() {
    let now = Instant::now();
    let mut world = room(now);
    world.request_transfer("forest", "Enter", "Spawn");
    world.apply(
        "moveToArea",
        &json!({"areaId":43, "areaName":"forest-2",
                "uoBranch":[{"entID":7,"strFrame":"r1","strPad":"Right"}]}),
        now,
    );
    assert_eq!(world.location(), Some(("forest", "r1", "Right")));
}

#[test]
fn a_transfer_uses_the_requested_landing_only_when_the_room_allows_it() {
    let now = Instant::now();
    for (request, area, kind, requested) in [
        ("forest", "forest-5", 0, false),
        ("forest-2222", "forest-2222", 0, false),
        ("forest-2222", "forest-1111", 1, false),
        ("forest-2222", "forest", 1, false),
        ("forest-2222", "house-2222", 1, false),
        ("forest", "forest-5", 1, true),
        ("forest-100000", "forest-41983", 1, true),
        ("forest-02222", "forest-2222", 1, true),
    ] {
        let mut world = room(now);
        world.request_transfer(request, "r4", "Left");
        world.apply(
            "moveToArea",
            &json!({"areaId":43, "areaName":area, "intType":kind.to_string(),
                    "uoBranch":[{"entID":7,"strFrame":"r1","strPad":"Right"}]}),
            now,
        );
        let me = world.me().unwrap();
        assert_eq!(
            (me.cell.as_str(), me.pad.as_str()),
            if requested {
                ("r4", "Left")
            } else {
                ("r1", "Right")
            },
            "{request} -> {area}, intType={kind}"
        );
    }
}

#[test]
fn aq_upgrade_belongs_to_the_local_character_until_the_next_login() {
    let now = Instant::now();
    let mut game = crate::state::GameState::default();
    let login = json!(["loginResponse", "-1", "true", "7", "hero"]);
    game.apply("loginResponse", &login, now);
    game.apply(
        "initUserDatas",
        &json!({"a":[
            {"uid":"7","data":{"CharID":123,"intLevel":42,"intAQ":"2","iUpgDays":-1}},
            {"uid":8,"data":{"intAQ":0}}
        ]}),
        now,
    );
    assert_eq!(game.world.character.aq_upgrade, Some(2));
    game.apply("initUserData", &json!({"uid":7,"data":{"iUpgDays":5}}), now);
    assert_eq!(game.world.character.aq_upgrade, Some(2));
    game.apply("initUserData", &json!({"uid":7,"data":{"intAQ":0}}), now);
    assert_eq!(game.world.character.aq_upgrade, Some(0));

    game.apply("loginResponse", &login, now);
    assert_eq!(game.world.character.aq_upgrade, None);
    assert_eq!(game.world.char_id(), None);
    assert_eq!(game.world.me().unwrap().level, None);
}

#[test]
fn delayed_user_details_cannot_restore_a_departed_player() {
    let now = Instant::now();
    let mut game = crate::state::GameState::default();
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "true", "7", "hero"]),
        now,
    );
    game.apply(
        "moveToArea",
        &json!({"areaId":42,"uoBranch":[{"entID":7,"strFrame":"Enter","strPad":"Spawn"}]}),
        now,
    );
    let friend = json!({"uid":"9","data":{"strUsername":"Friend","intLevel":60}});
    game.world.enter_player(EntityId(9), "friend");
    game.world.leave_player(EntityId(9));
    game.apply(
        "initUserDatas",
        &json!({"a":[friend, {"uid":7,"data":{"strUsername":"Hero","CharID":123}}]}),
        now,
    );
    assert_eq!(game.world.char_id(), Some(123));
    assert!(game.world.player_named("Friend").is_none());
    assert_eq!(game.world.players().count(), 1);

    game.world.enter_player(EntityId(9), "friend");
    game.apply("initUserData", &friend, now);
    assert_eq!(game.world.player_named("Friend").unwrap().level, Some(60));
    assert_eq!(game.world.players().count(), 2);
}

#[test]
fn delayed_user_details_cannot_carry_a_player_into_another_room() {
    let now = Instant::now();
    let mut world = room(now);
    world.move_to_cell("r2", "Left");
    assert_eq!(world.unfetched_cellmates(), [EntityId(8)]);
    world.apply(
        "moveToArea",
        &json!({"areaId":43,"uoBranch":[{"entID":7,"strFrame":"Enter","strPad":"Spawn"}]}),
        now,
    );
    let friend = json!({"uid":8,"data":{"strUsername":"Friend","intLevel":60}});
    world.apply("initUserData", &friend, now);
    assert!(world.player_named("Friend").is_none());
    assert_eq!(world.players().count(), 1);

    world.apply(
        "uotls",
        &json!({"unm":"friend","o":{"entID":8,"strFrame":"Enter","strPad":"Left"}}),
        now,
    );
    assert_eq!(world.unfetched_cellmates(), [EntityId(8)]);
    world.apply("initUserData", &friend, now);
    assert_eq!(world.player_named("Friend").unwrap().level, Some(60));
    assert_eq!(world.players().count(), 2);
}

#[test]
fn xt_and_json_patches_merge_without_changing_unrelated_vitals() {
    let now = Instant::now();
    let mut world = room(now);
    world.move_to_cell("r2", "Left");
    world.walk(200, 350);
    world.apply(
        "uotls",
        &json!([
            "uotls",
            "42",
            "Friend",
            "strFrame:Enter,strPad:Center,tx:44,ty:55,afk:true"
        ]),
        now,
    );
    let friend = world.player_named("friend").unwrap();
    assert_eq!(friend.position, Some((44, 55)));
    assert_eq!(friend.cell, "Enter");
    assert!(friend.afk);
    assert_eq!(world.location(), Some(("battleunderb", "r2", "Left")));
    assert_eq!(world.me().unwrap().position, Some((200, 350)));
    world.apply(
        "ct",
        &json!({"p":{"hero":{"intState":2,"intHP":"900"}}, "m":{"2":{"intHP":"0","intState":0}}}),
        now,
    );
    assert!(world.alive());
    assert_eq!(world.me().unwrap().vitals.mp, Some(80));
    assert!(!world.monster(MonMapId(2)).unwrap().alive());
    world.apply(
        "mtls",
        &json!(["mtls", "42", "2", "intHP:410,intState:1"]),
        now,
    );
    let monster = world.monster(MonMapId(2)).unwrap();
    assert_eq!(monster.vitals.hp, Some(410));
    assert!(monster.alive());
    world.apply("cb", &json!({"p":{"Hero":{"intState":0, "intHP":0}}}), now);
    assert!(world.dead());
    world.apply(
        "uotls",
        &json!({"unm":"hero","o":{"intHP":500,"intState":"1","strFrame":"Enter","strPad":"Spawn"}}),
        now,
    );
    assert!(world.alive());
    assert_eq!(world.me().unwrap().position, None);
    world.apply("exitArea", &json!(["exitArea", "42", "8", "friend"]), now);
    assert!(world.player_named("friend").is_none());
}

#[test]
fn hud_reconciles_seeded_stacks_refresh_and_removal_separately_from_applied_values() {
    let now = Instant::now();
    let mut world = room(now);
    world.apply(
        "auSnap",
        &json!({"unm":"hero","au":[["Guard","i1",3,2,1,8]]}),
        now,
    );
    let later = now + Duration::from_secs(1);
    world.apply("ct", &json!({"a":[
        {"cmd":"aura++", "cInf":"p:7", "tInf":"p:7", "auras":[{"nam":"Stun", "isNew":true, "cat":"stun", "t":"s", "dur":4, "val":3}]},
        {"cmd":"aura+", "cInf":"p:7", "tInf":"m:1,m:9,m:2", "auras":[{"nam":"Burn", "t":"s", "dur":6, "stk":3, "isNew":true}]}
    ]}), now);
    world.apply(
        "aura+",
        &json!({"cInf":"p:7", "tInf":"p:7","auras":[{"nam":"Stun","val":4,"t":"s","dur":2}]}),
        later,
    );
    let auras = &world.me().unwrap().auras;
    assert_eq!(auras.hud[0].duration, 8.0);
    assert_eq!(auras.hud[1].duration, 4.0);
    assert_eq!(auras.hud[1].expires, Some(now + Duration::from_secs(3)));
    assert_eq!(auras.applied[0].value, json!(4));
    assert!(auras.disabled(later));
    world.apply(
        "aura--",
        &json!({"tInf":"m:1,m:2", "aura":{"nam":"Burn","stk":1,"dur":3}}),
        later,
    );
    for id in [MonMapId(1), MonMapId(2)] {
        let auras = &world.monster(id).unwrap().auras;
        assert_eq!(auras.hud[0].stacks, 1);
        assert!(auras.applied.is_empty());
    }
    world.apply("mtls", &json!({"id":1,"o":{"intState":0}}), later);
    assert!(world.monster(MonMapId(1)).unwrap().auras.hud.is_empty());
    world.apply("clearAuras", &json!({}), later);
    let auras = &world.me().unwrap().auras;
    assert!(!auras.disabled(later));
    assert_eq!(auras.hud.len(), 1);
    assert_eq!(auras.hud[0].name, "Guard");
}

#[test]
fn partial_updates_count_a_kill_once_and_never_overwrite_an_explicit_hp() {
    let now = Instant::now();
    let mut world = room(now);
    world.kill_locks.push(("r2".into(), 2));
    world.target = Some(MonMapId(1));
    for _ in 0..3 {
        world.apply("mtls", &json!(["mtls", 42, 1, "intHP:0"]), now);
    }
    assert!(world.locked("r2"));
    assert_eq!(world.target, None);
    assert!(!world.monster(MonMapId(1)).unwrap().alive());
    world.apply("cb", &json!({"m":{"1":{"intHP":0,"intState":1}}}), now);
    assert_eq!(world.monster(MonMapId(1)).unwrap().vitals.hp, Some(0));
    world.apply("respawnMon", &json!(["respawnMon", 42, "1,2"]), now);
    assert_eq!(world.monster(MonMapId(1)).unwrap().vitals.hp, Some(420));
    assert_eq!(world.monster(MonMapId(2)).unwrap().vitals.hp, Some(110));
    world.apply("ct", &json!({"m":{"1":{"intState":0}}}), now);
    assert!(!world.locked("r2"));

    // A respawn can precede the first HP snapshot for this spawn.
    let id = MonMapId(1);
    world.monsters[world.by_id[&id]].vitals.max_hp = None;
    world.apply("respawnMon", &json!(["respawnMon", 42, "1"]), now);
    assert_eq!(world.monster(id).unwrap().vitals.hp, None);
    world.apply("ct", &json!({"m":{"1":{"intState":0}}}), now);
    assert_eq!(world.monster_deaths(), &[id]);
    world.apply("mtls", &json!(["mtls", 42, 1, "intHP:0"]), now);
    assert!(world.monster_deaths().is_empty());
}

#[test]
fn delayed_character_details_fill_vitals_and_wallet_deltas_follow_their_currency() {
    let now = Instant::now();
    let mut world = World::default();
    world.identify(EntityId(7), "Hero");
    world.apply("moveToArea", &json!({"areaId":1,"pvpTeam":0}), now);
    assert!(world.pvp);
    world.apply("ct", &json!({"p":{"hero":{"intHP":100}}}), now);
    world.apply(
        "initUserData",
        &json!({"uid":7,"data":{
            "intHP":800,"intHPMax":900,"intMP":45,"intState":1,
            "intGold":100,"intCoins":"25","iCP":899,"iBoostG":1
        }}),
        now,
    );
    let me = world.me().unwrap();
    assert_eq!((me.vitals.hp, me.vitals.max_hp), (Some(100), Some(900)));
    assert!(world.alive());
    assert!(world.character.boosted("gold", now));
    assert!(
        !world
            .character
            .boosted("gold", now + Duration::from_secs(1))
    );
    assert_eq!(world.character.rank, Some(1));
    world.apply("sellItem", &json!({"intAmount":"40","bCoins":0}), now);
    world.apply("sellItem", &json!({"intAmount":3,"bCoins":"1"}), now);
    world.apply("enhanceItemShop", &json!({"iCost":"120"}), now);
    world.apply("addGoldExp", &json!({"intGold":5,"iCP":1}), now);
    assert_eq!(world.character.rank, Some(2));
    assert_eq!(
        (world.character.gold, world.character.coins),
        (Some(25), Some(28))
    );
    world.apply("moveToArea", &json!({"areaId":2}), now);
    assert!(!world.pvp);
}

#[test]
fn stat_deltas_preserve_earlier_values_and_only_our_pet_changes_skill_requirements() {
    let now = Instant::now();
    let mut world = room(now);
    world.apply("stu", &json!({"sta":{"str":100,"$tdo":0.3}}), now);
    world.apply("stu", &json!({"sta":{"$tdo":0.1}}), now);
    assert_eq!(world.character.stats, json!({"str":100,"$tdo":0.1}));
    world.apply(
        "equipItem",
        &json!({"uid":7,"strES":"pe","sMeta":"battlepet"}),
        now,
    );
    world.apply("unequipItem", &json!({"uid":8,"strES":"pe"}), now);
    assert_eq!(world.character.pet, "battlepet");
    world.apply("unequipItem", &json!({"uid":7,"strES":"pe"}), now);
    assert!(world.character.pet.is_empty());
}

#[test]
fn replacing_a_spawn_keeps_its_position_and_respawns_the_new_monster() {
    let now = Instant::now();
    let mut world = room(now);
    let id = MonMapId(1);
    world.target = Some(id);
    world.apply(
        "aura+",
        &json!({"tInf":"m:1","auras":[{"nam":"Fire","isNew":true}]}),
        now,
    );
    assert!(!world.monster(id).unwrap().auras.hud.is_empty());
    world.apply("spcs", &json!(["spcs", "42", "1", "6"]), now);
    assert_eq!(world.target, None);
    let monster = world.monster(id).unwrap();
    assert_eq!(monster.definition.id, MonsterId(6));
    assert_eq!(monster.definition.name, "Slime");
    assert_eq!(monster.cell, "Enter");
    assert!(monster.auras.hud.is_empty());
    assert!(monster.vitals.dead());
    world.apply("respawnMon", &json!(["respawnMon", "42", "1"]), now);
    let monster = world.monster(id).unwrap();
    assert!(monster.alive());
    assert_eq!(monster.vitals.hp, Some(200));
    assert_eq!(monster.level, 5);
}

#[test]
fn item_actions_refresh_restrictions_from_the_merged_skill() {
    let now = Instant::now();
    let mut world = room(now);
    world.apply(
        "sAct",
        &json!({"actions":{"active":[{
            "ref":"i1","nam":"Item","lock":1,"sp":2,"mp":7,"tgt":"f","tgtMax":3,
            "filter":"Human","checkPet":"Cat","toggleAoe":"mode","toggleAoeLimit":4
        }]}}),
        now,
    );
    world.apply(
        "seia",
        &json!({"iRes":1,"o":{
            "ref":"ignored","nam":"Potion","lock":0,"sp":0,"filter":"Undead",
            "pet":"Wolf","toggleAoeLimit":6
        }}),
        now,
    );
    let slot = crate::model::combat::Skill::ITEM_SLOT;
    let skill = world.character.skills[slot].as_ref().unwrap();
    assert!(!skill.locked);
    assert_eq!(skill.spirit, Some(0));
    assert_eq!(skill.race.as_deref(), Some("Undead"));
    assert_eq!(skill.pet, None);
    assert_eq!(skill.toggle, Some(("mode".into(), 6)));
    assert_eq!((skill.mana, skill.max_targets), (7, 1));
    assert_eq!((&*skill.reference, &*skill.name), ("i1", "Item"));
    world.apply("seia", &json!({"iRes":1,"o":{"isOK":false}}), now);
    assert!(world.character.skills[slot].as_ref().unwrap().locked);
}

#[test]
fn a_refused_consumable_does_not_inherit_the_previous_action() {
    let now = Instant::now();
    let mut world = room(now);
    world.apply(
        "sAct",
        &json!({"actions":{"active":[{"ref":"i1","sArg1":"101","tgt":"h"}]}}),
        now,
    );
    world
        .character
        .set_consumable(Some(crate::ItemId(102)), now);
    world.apply("seia", &json!({"iRes":0}), now);
    assert!(
        world
            .character
            .consumable_locked(now + Duration::from_secs(6))
    );
    world.apply("seia", &json!({"iRes":1,"ItemID":101,"o":{"tgt":"h"}}), now);
    assert!(world.character.consumable_locked(now));
    world.apply("seia", &json!({"iRes":1,"ItemID":102,"o":{"tgt":"s"}}), now);
    assert!(!world.character.consumable_locked(now));
}

#[test]
fn another_players_equipment_does_not_change_our_class_or_costume() {
    let mut game = crate::state::GameState::default();
    let now = Instant::now();
    game.apply(
        "loginResponse",
        &json!(["loginResponse", "-1", "true", "7", "hero"]),
        now,
    );
    game.apply(
        "loadInventoryBig",
        &json!({"items":[
            {"ItemID":11, "sES":"ar","sType":"Class","bEquip":1,"bWear":1},
            {"ItemID":12, "sES":"ar","sType":"Class"}
        ]}),
        now,
    );
    for cmd in ["equipItem", "wearItem"] {
        game.apply(cmd, &json!({"uid":8,"ItemID":12}), now);
    }
    let bag = game
        .inventory
        .get(crate::state::inventory::Place::Bag)
        .unwrap();
    assert_eq!(bag.equipped().next().unwrap().id, crate::ItemId(11));
    assert!(bag.by_id(crate::ItemId(11)).next().unwrap().flag("bWear"));
    game.apply("equipItem", &json!({"uid":"7","ItemID":12}), now);
    let bag = game
        .inventory
        .get(crate::state::inventory::Place::Bag)
        .unwrap();
    assert_eq!(bag.equipped().next().unwrap().id, crate::ItemId(12));
}
