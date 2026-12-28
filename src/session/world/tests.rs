use mira_protocol::EntityId;
use serde_json::json;

use super::*;
use crate::bridge::to_json;

fn world() -> World {
    let mut world = World::default();
    world.identify(EntityId(7), "hero");
    world.apply("moveToArea",&json!({
        "areaId":"42","areaName":"battleunderb-27",
        "uoBranch":[{"entID":7,"strUsername":"Hero","strFrame":"Enter","intHP":"100","intState":1}],
        "mondef":[{"MonID":"17","strMonName":" Skeleton Warrior "}],
        "monmap":[{"MonMapID":"10","strFrame":"r2"},{"MonMapID":15,"strFrame":"Enter"},{"MonMapID":17,"strFrame":"Enter"}],
        "monBranch":[{"MonMapID":10,"MonID":17,"intHP":150,"intState":1},
                     {"MonMapID":15,"MonID":17,"intHP":0,"intState":0},
                     {"MonMapID":17,"MonID":17,"intHP":150,"intState":1}]
    }),Instant::now());
    world.apply(
        "initUserData",
        &json!({"uid":"7","data":{"CharID":99,"strUsername":"Hero","strClassName":"Mage"}}),
        Instant::now(),
    );
    world
}

#[test]
fn regular_reads_require_known_fields_and_leave_movie_state_to_ruffle() {
    let world = world();
    assert_eq!(
        read(&world, "player.getHp", &[], false),
        Some(Value::Number(100.0))
    );
    assert_eq!(
        read(&world, "player.getCharId", &[], false),
        Some(Value::Number(99.0))
    );
    for callback in [
        "player.getMp",
        "player.hasAvatar",
        "player.getReadiness",
        "player.getPosition",
        "combat.getTarget",
        "world.getMonsters",
        "world.isMonsterAvailable",
        "world.isCellReady",
        "world.getLocation",
    ] {
        assert_eq!(read(&world, callback, &[], false), None, "{callback}");
    }
}

#[test]
fn lite_avatar_object_reads_follow_the_local_character_and_level_updates() {
    let mut world = world();
    let now = Instant::now();
    world.apply(
        "initUserData",
        &json!({"uid":7,"data":{"intLevel":"42","intAQ":2}}),
        now,
    );
    let get = |world: &World, path: &'static str, lite| {
        read(world, "flash.getGameObject", &[Value::from(path)], lite)
    };
    let level = "world.myAvatar.objData.intLevel";
    for (path, expected) in [
        ("world.myAvatar.objData.CharID", "99"),
        (level, "42"),
        ("world.myAvatar.objData.intAQ", "2"),
    ] {
        assert_eq!(
            get(&World::default(), path, true),
            Some(Value::from("null"))
        );
        assert_eq!(get(&world, path, true), Some(Value::from(expected)));
        assert_eq!(get(&world, path, false), None);
    }
    assert_eq!(get(&world, "world.myAvatar.objData", true), None);
    world.apply("levelUp", &json!({"intLevel":43}), now);
    assert_eq!(get(&world, level, true), Some(Value::from("43")));
    world.apply("uotls", &json!({"unm":"hero","o":{"intLevel":44}}), now);
    assert_eq!(get(&world, level, true), Some(Value::from("44")));
}

#[test]
fn hunt_prefers_the_local_match_and_selects_living_monsters_after_a_jump() {
    let mut world = world();
    let query = Value::String("skeleton warrior".into());
    let rows = read(
        &world,
        "world.getMonsters",
        &[Value::Null, query.clone(), Value::String("Enter".into())],
        true,
    )
    .unwrap();
    let rows = to_json(rows);
    assert_eq!(rows[0]["cell"], "r2");
    assert_eq!(rows[0]["available"], false);
    assert_eq!(rows[1]["available"], false);
    assert_eq!(rows[2]["available"], true);
    let spawned = |id| read(&world, "skua.monsterSpawnReady", &[Value::Number(id)], true);
    assert_eq!(spawned(15.0), Some(Value::Bool(false)));
    assert_eq!(spawned(17.0), Some(Value::Bool(true)));
    assert_eq!(
        read(
            &world,
            "world.getAvailableMonstersHere",
            std::slice::from_ref(&query),
            true
        ),
        Some(Value::Number(17.0))
    );
    world.move_to_cell("r2", "Left");
    assert_eq!(
        read(&world, "world.getAvailableMonstersHere", &[query], true),
        Some(Value::Number(10.0))
    );
    assert_eq!(
        read(
            &world,
            "world.isCellReady",
            &[Value::String("r2".into()), Value::String("Spawn".into())],
            true
        ),
        Some(Value::Bool(false))
    );
    let at = to_json(read(&world, "world.getLocation", &[], true).unwrap());
    assert_eq!(at["area"], "battleunderb-27");
    assert_eq!(at["label"], "r2");
    assert_eq!(at["strUsername"], "Hero");
}

#[tokio::test(start_paused = true)]
async fn skua_hud_stacks_and_active_values_follow_separate_aura_lists() {
    let mut world = world();
    let now = tokio::time::Instant::now().into_std();
    world.apply(
        "ct",
        &json!({"a":[
            {"cmd":"aura++","tInf":"p:7","cInf":"m:17","auras":[
                {"nam":"Guard","t":"s","dur":5,"stk":3,"desc":"Shield","isNew":true,"val":2.5},
                {"nam":"Guard","t":"s","dur":5,"stk":3,"isNew":true,"val":1.5},
                {"nam":"Gone","e":1,"isNew":true}
            ]}
        ]}),
        now,
    );
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    let subject = Value::String("Self".into());
    let guard = Value::String("guard".into());
    let rows = |callback, args: &[Value]| {
        let Value::String(raw) = read(&world, callback, args, true).unwrap() else {
            panic!()
        };
        serde_json::from_str::<serde_json::Value>(&raw).unwrap()
    };
    let hud = rows("skua.GetAuraSnapshots", std::slice::from_ref(&subject));
    assert_eq!(hud[0]["remaining"], 4.0);
    assert_eq!(hud[0]["desc"], "Shield");
    let applied = rows("skua.selfAuras", &[]);
    assert_eq!(applied.as_array().unwrap().len(), 2);
    assert!(applied[0]["ts"].as_u64().is_some());
    let args = [subject, guard];
    assert_eq!(
        read(&world, "skua.getAuraStacks", &args, true),
        Some(Value::Number(3.0))
    );
    assert_eq!(
        read(&world, "skua.GetAuraRuleStacks", &args, true),
        Some(Value::String("4".into()))
    );
}
