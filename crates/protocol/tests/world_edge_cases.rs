use std::sync::Arc;

use mira_protocol::encode::Boost;
use mira_protocol::swf_scan::{Cell, Door, MapFile, Pad};
use mira_protocol::world::{CellMove, InvCat, LoginFailure, Target};
use mira_protocol::{
    Clock, EntityId, FactionId, ItemId, ManualClock, MonMapId, QuestId, ShopId, World, WorldEvent,
    parse,
};

fn packet(body: &str) -> String {
    if body.starts_with('%') {
        body.to_owned()
    } else {
        format!(r#"{{"t":"xt","b":{{"o":{body}}}}}"#)
    }
}

fn send(w: &mut World, ms: i64, body: &str) -> Vec<WorldEvent> {
    let text = packet(body);
    let events = w.apply(&parse(&text).unwrap(), ms);
    for event in &events {
        if let WorldEvent::Malformed(section) = event {
            panic!("malformed {section}");
        }
    }
    events
}

fn login() -> World {
    let mut w = World::new();
    send(
        &mut w,
        0,
        "%xt%loginResponse%-1%true%8%Oak%Welcome%2000-01-01T00:00:00%",
    );
    w
}

#[test]
fn login_distinguishes_success_from_unknown_flags() {
    for flag in ["1", "true", "True"] {
        let mut w = World::new();
        let packet = format!("%xt%loginResponse%-1%{flag}%8%Oak%Welcome%");
        assert_eq!(send(&mut w, 0, &packet), [WorldEvent::LoggedIn]);
        assert_eq!(w.uid, Some(EntityId(8)));
    }

    let mut w = World::new();
    let packet = parse("%xt%loginResponse%-1%yes%8%Oak%Welcome%").unwrap();
    assert_eq!(
        w.apply(&packet, 0),
        [WorldEvent::Malformed("loginResponse")]
    );
    assert_eq!(w.uid, None);
}

#[test]
fn classifies_login_failures_without_echoing_server_credentials() {
    let mut w = World::new();
    for (packet, reason) in [
        (
            "%xt%loginResponse%-1%0%-1%%Server requires AQW game version 5.40 or higher.%",
            LoginFailure::GameVersion("5.40".into()),
        ),
        (
            "%xt%loginResponse%-1%false%-1%%Blocked. Access will be restored shortly.%",
            LoginFailure::TemporaryLockout,
        ),
        (
            "%xt%loginResponse%-1%0%-1%%private%",
            LoginFailure::Rejected,
        ),
        ("%xt%multiLoginWarning%-1%", LoginFailure::MultiLogin),
    ] {
        assert_eq!(send(&mut w, 0, packet), [WorldEvent::LoginFailed(reason)]);
    }
    assert_eq!(w.uid, None);
    assert_eq!(
        send(&mut w, 0, "%xt%logoutWarning%-1%wait%37%"),
        [WorldEvent::LogoutWarning(37)]
    );
    for (cmd, event) in [
        ("server", WorldEvent::Server("hi".into())),
        ("warning", WorldEvent::Warning("hi".into())),
        ("notify", WorldEvent::Notify("hi".into())),
    ] {
        assert_eq!(send(&mut w, 0, &format!("%xt%{cmd}%-1%hi%more%")), [event]);
    }
}

#[test]
fn level_up_replaces_experience_and_level() {
    let mut w = login();
    send(&mut w, 0, r#"{"cmd":"addGoldExp","intExp":200}"#);
    send(
        &mut w,
        1,
        r#"{"cmd":"levelUp","xp":"17","intExpToLevel":480,"intLevel":"3"}"#,
    );
    assert_eq!((w.exp, w.exp_to_level, w.me().unwrap().level), (17, 480, 3));
}

#[test]
fn character_data_survives_room_changes_and_guild_notifications_update_it() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"initUserData","uid":8,"data":{"strUsername":"Oak",
        "guild":{"Name":"Forest"},"strGender":"F","intAccessLevel":"40","intActivationFlag":1}}"#,
    );
    send(
        &mut w,
        1,
        r#"{"cmd":"moveToArea","areaId":1,"strMapName":"house","houseData":{"unm":"Oak"}}"#,
    );
    assert_eq!(w.room.house_owner.as_deref(), Some("Oak"));
    assert_eq!((w.access_level, w.activation), (40, 1));
    assert_eq!(w.me().unwrap().guild.as_deref(), Some("Forest"));
    assert_eq!(w.me().unwrap().gender, "F");
    send(&mut w, 2, r#"{"cmd":"gr","unm":"OAK"}"#);
    assert!(w.me().unwrap().guild.is_none());
    send(
        &mut w,
        3,
        r#"{"cmd":"ga","unm":"oak","guild":{"Name":"Wood"}}"#,
    );
    send(
        &mut w,
        4,
        r#"{"cmd":"moveToArea","areaId":2,"pvpTeam":"1",
        "uoBranch":[{"strUsername":"ash","uoName":"Ash","entID":9,"pvpTeam":2}]}"#,
    );
    assert!(w.room.house_owner.is_none());
    assert_eq!(w.me().unwrap().guild.as_deref(), Some("Wood"));
    assert_eq!(w.me().unwrap().pvp_team, Some(1));
    assert_eq!(w.room.players["ash"].pvp_team, Some(2));
    assert_eq!(w.room.players["ash"].display_name, "Ash");
    assert_eq!(w.room.players["ash"].name, "ash");
}

#[test]
fn monsters_change_sides_relative_to_the_current_pvp_team() {
    let mut w = login();
    send(
        &mut w,
        1,
        r#"{"cmd":"moveToArea","areaId":2,"pvpTeam":1,
        "monBranch":[{"MonMapID":3,"react":[0,1],"iLvl":"55"}]}"#,
    );
    let id = MonMapId(3);
    assert_eq!(w.room.monsters[&id].level, Some(55));
    assert!(w.room.monsters[&id].friendly);
    send(&mut w, 2, r#"{"cmd":"mtls","id":3,"o":{"react":"1,0"}}"#);
    assert!(!w.room.monsters[&id].friendly);
    send(
        &mut w,
        3,
        r#"{"cmd":"cb","m":{"3":{"react":"0,1","intHP":345}}}"#,
    );
    assert!(w.room.monsters[&id].friendly);
    assert_eq!(w.room.monsters[&id].vitals.hp, Some(345));
}

#[test]
fn successful_preferences_replace_named_loadouts_and_keep_custom_fields() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadPrefs","success":true,"result":{"loadouts":{
        "Boss":{"Weapon":9,"colors":{"hair":"red"}},"empty":null,"":{}}}}"#,
    );
    send(&mut w, 1, r#"{"cmd":"loadPrefs","success":0}"#);
    assert_eq!(w.loadouts.len(), 1);
    assert_eq!(w.loadouts["Boss"]["Weapon"], 9);
    assert_eq!(w.loadouts["Boss"]["colors"]["hair"], "red");
    send(&mut w, 2, r#"{"cmd":"loadPrefs","success":1,"result":{}}"#);
    assert!(w.loadouts.is_empty());
}

#[test]
fn room_changes_clear_old_metadata_and_doors_respect_kill_locks() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"moveToArea","areaId":3,"objLock":{"Vault":"2"},"intKillCount":1,
        "monBranch":[{"MonMapID":1,"intHP":30,"intState":2}]}"#,
    );
    let door = |id, instance: &str, cell: &str| Door {
        frame: 0,
        id,
        instance: instance.into(),
        cell: cell.into(),
        pad: "Left".into(),
    };
    w.set_map_file(Arc::new(MapFile {
        cells: vec![
            Cell {
                frame: 0,
                name: "Enter".into(),
            },
            Cell {
                frame: 1,
                name: "Vault".into(),
            },
        ],
        pads: vec![Pad {
            frame: 1,
            name: "Left".into(),
            x: 10.0,
            y: 12.0,
        }],
        doors: vec![door(11, "ia7", "Bridge"), door(7, "ia1", "Vault")],
        items: vec![],
    }));
    assert!(send(&mut w, 0, "%xt%mtcid%-1%7%").is_empty());
    assert_eq!(w.me().unwrap().cell, "Enter");
    send(&mut w, 0, r#"{"cmd":"ct","m":{"1":{"intHP":0}}}"#);
    send(&mut w, 0, "%xt%mtcid%-1%7%");
    let me = w.me().unwrap();
    assert_eq!((&*me.cell, &*me.pad, me.x, me.y), ("Vault", "Left", 10, 12));
    send(&mut w, 0, "%xt%gtc%-1%Enter%Spawn%");
    send(&mut w, 0, "%xt%mtcid%-1%1%");
    assert_eq!(w.me().unwrap().cell, "Vault");
    assert_eq!(
        send(&mut w, 0, "%xt%dungeonMTC%-1%true%Last,Right%"),
        [WorldEvent::Moved(CellMove::Dungeon)]
    );
    assert_eq!(w.me().unwrap().cell, "Last");
    send(&mut w, 0, "%xt%resTimed%-1%");
    assert_eq!(w.me().unwrap().cell, "Enter");
    send(&mut w, 0, "%xt%resTimed%-1%Exit%North%");
    assert_eq!(w.me().unwrap().pad, "North");
    send(
        &mut w,
        0,
        r#"{"cmd":"moveToArea","areaId":4,"objLock":false}"#,
    );
    assert!(w.room.map.is_none() && w.room.monsters.is_empty());
    assert!(!w.room.locked("Vault"));
}

#[test]
fn map_arrival_resolves_queued_doors_and_backfills_only_pad_positions() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"moveToArea","areaId":3,"uoBranch":[
            {"strUsername":"Elm","strFrame":"Hall","strPad":"Left","tx":0,"ty":0},
            {"strUsername":"Ash","strFrame":"Hall","strPad":"Left","tx":18,"ty":25}]}"#,
    );
    let map = Arc::new(MapFile {
        cells: vec![
            Cell {
                frame: 0,
                name: "Enter".into(),
            },
            Cell {
                frame: 1,
                name: "Hall".into(),
            },
        ],
        pads: vec![Pad {
            frame: 1,
            name: "Left".into(),
            x: 50.0,
            y: 60.0,
        }],
        doors: vec![Door {
            frame: 0,
            id: 7,
            instance: "ia7".into(),
            cell: "Hall".into(),
            pad: "Left".into(),
        }],
        ..MapFile::default()
    });
    assert!(send(&mut w, 0, "%xt%mtcid%-1%7%").is_empty());
    assert!(send(&mut w, 0, "%xt%dungeonMTC%-1%false%End,Right%").is_empty());
    assert_eq!(w.me().unwrap().cell, "Enter");
    assert_eq!(w.set_map_file(map), [WorldEvent::Moved(CellMove::Door)]);
    let me = w.me().unwrap();
    assert_eq!((&*me.cell, &*me.pad, me.x, me.y), ("Hall", "Left", 50, 60));
    let position = |w: &World, name: &str| {
        let p = &w.room.players[name];
        (p.x, p.y)
    };
    assert_eq!(position(&w, "elm"), (50, 60));
    assert_eq!(position(&w, "ash"), (18, 25));
    send(&mut w, 1, "%xt%uotls%-1%Ash%tx:0,ty:0%");
    assert_eq!(position(&w, "ash"), (50, 60));
    send(
        &mut w,
        2,
        r#"{"cmd":"uotls","unm":"Elm","o":{"tx":11,"ty":12}}"#,
    );
    send(
        &mut w,
        3,
        r#"{"cmd":"uotls","unm":"Elm","o":{"strFrame":"Hall","strPad":"Left"}}"#,
    );
    assert_eq!(position(&w, "elm"), (50, 60));
    assert_eq!(
        send(&mut w, 4, "%xt%mtcid%-1%9%"),
        [WorldEvent::UnresolvedDoor(9)]
    );
}

#[test]
fn newer_movement_cancels_queued_doors() {
    for movement in [
        "%xt%gtc%-1%Enter%Spawn%",
        "%xt%dungeonMTC%-1%true%End,Right%",
        "%xt%resTimed%-1%",
        r#"{"cmd":"moveToArea","areaId":7}"#,
    ] {
        let mut w = login();
        send(&mut w, 0, "%xt%mtcid%-1%99%");
        send(&mut w, 1, movement);
        assert!(w.set_map_file(Arc::default()).is_empty());
    }
    let mut w = login();
    send(&mut w, 0, "%xt%mtcid%-1%99%");
    w.record_outgoing("moveToCell", &["Hall", "Left"], 1);
    assert!(w.set_map_file(Arc::default()).is_empty());
}

#[test]
fn xt_afk_ignores_unknown_values_without_losing_other_player_fields() {
    let mut w = login();
    send(&mut w, 0, "%xt%uotls%-1%Oak%afk:1%");
    assert!(!w.me().unwrap().afk);
    send(&mut w, 0, r#"{"cmd":"uotls","unm":"Oak","o":{"afk":1}}"#);
    assert!(w.me().unwrap().afk);
    send(&mut w, 0, "%xt%uotls%-1%Oak%afk:0%");
    send(&mut w, 0, "%xt%uotls%-1%Oak%afk:unknown,bResting:true%");
    let me = w.me().unwrap();
    assert!(me.afk && me.resting);
    send(&mut w, 0, "%xt%uotls%-1%Oak%afk:false%");
    assert!(!w.me().unwrap().afk);
    send(&mut w, 0, "%xt%uotls%-1%Elm%afk:1%");
    assert!(!w.room.players.contains_key("elm"));
}

#[test]
fn player_join_patches_and_exit_follow_case_insensitive_identity() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"uotls","unm":"elm","o":{"strUsername":"Elm","entID":"9","intHP":95,"strFrame":"Here"}}"#,
    );
    send(&mut w, 0, "%xt%uotls%-1%ELM%afk:true,tx:42,ty:33%");
    send(
        &mut w,
        0,
        r#"{"cmd":"cb","p":{"ELM":{"intHP":null,"intMP":"10"}}}"#,
    );
    let elm = &w.room.players["elm"];
    assert_eq!(
        (elm.vitals.hp, elm.vitals.mp, elm.afk, elm.x),
        (Some(95), Some(10), true, 42)
    );
    w.record_outgoing("gar", &["1", "a1>p:9"], 10);
    assert_eq!(w.target, Some(Target::Player(EntityId(9))));
    send(
        &mut w,
        0,
        r#"{"cmd":"aura+","tInf":"p:9","aura":{"nam":"Focus"}}"#,
    );
    send(&mut w, 0, "%xt%exitArea%-1%9%eLm%");
    assert!(w.target.is_none() && !w.room.players.contains_key("elm"));
    send(&mut w, 0, "%xt%uotls%-1%Elm%strUsername:Elm,entID:9%");
    assert_eq!(w.room.players["elm"].auras.active(0).count(), 0);
}

#[test]
fn hp_only_death_and_multiple_respawns_preserve_intervening_damage() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"moveToArea","areaId":5,"mondef":[{"MonID":99,"intHPMax":500}],
        "monmap":[{"MonMapID":1,"MonID":99,"strFrame":"Field"}],
        "monBranch":[{"MonMapID":1,"intHP":1840,"intHPMax":1840,"intState":2},
                     {"MonMapID":2,"intHP":700,"intHPMax":700,"intState":2}]}"#,
    );
    w.record_outgoing("gar", &["3", "a2>m:1"], 10);
    let events = send(
        &mut w,
        10,
        r#"{"cmd":"cb","m":{"1":{"intHP":0},"2":{"intState":"0"}}}"#,
    );
    assert_eq!(
        events,
        [
            WorldEvent::MonsterKilled(MonMapId(1)),
            WorldEvent::MonsterKilled(MonMapId(2))
        ]
    );
    assert_eq!(w.target, None);
    assert!(send(&mut w, 20, "%xt%mtls%-1%1%intState:0,intHP:0%").is_empty());
    send(&mut w, 30, "%xt%mtls%-1%2%intState:1,intHP:700,intMP:100%");
    send(
        &mut w,
        40,
        r#"{"cmd":"ct","m":{"2":{"intHP":422,"intState":2}}}"#,
    );
    send(&mut w, 50, "%xt%respawnMon%-1%1,2%");
    let one = &w.room.monsters[&MonMapId(1)];
    let two = &w.room.monsters[&MonMapId(2)];
    assert_eq!(one.vitals.hp, Some(1840));
    assert_eq!(one.cell, "Field");
    assert_eq!(
        (two.vitals.hp, two.vitals.max_hp, two.vitals.state),
        (Some(422), Some(700), Some(2))
    );
    send(&mut w, 60, "%xt%spcs%-1%1%99%");
    let v = w.room.monsters[&MonMapId(1)].vitals;
    assert_eq!((v.hp, v.state, v.max_hp), (Some(0), Some(0), Some(500)));
    assert_eq!(w.room.kills, 2);
}

#[test]
fn combat_orders_results_and_animations_even_when_the_wire_keys_are_reversed() {
    let mut w = login();
    let events = send(
        &mut w,
        5,
        r#"{"cmd":"ct",
        "anims":[{"strFrame":"A","tInf":"m:1,m:2","cInf":"p:8","animStr":"Hit","strAnim":"Wrong","strl":"Spell","fx":"w","msg":["One","Two"]},{"msg":"Three"}],
        "sarsa":[{"cInf":"p:8","iRes":1,"actID":"3","a":[{"hp":20,"type":"crit","actRef":"a2","tInf":"m:2"}]}],
        "sara":[{"iRes":1,"actionResult":{"hp":"-5","type":"heal","cInf":"p:8","tInf":"p:8"}}],
        "a":[{"cmd":"aura+","tInf":"m:2","aura":{"nam":"Focus"}}],
        "m":{"2":{"intState":2,"intHP":90}}}"#,
    );
    let [
        WorldEvent::Action(heal),
        WorldEvent::SkillResult { act_id: 3, .. },
        WorldEvent::Action(hit),
        WorldEvent::Animation(anim),
        WorldEvent::CombatMessage { text: a, .. },
        WorldEvent::CombatMessage { text: b, .. },
        WorldEvent::Animation(_),
        WorldEvent::CombatMessage { text: c, .. },
    ] = &events[..]
    else {
        panic!("{events:?}");
    };
    assert_eq!(heal.hp, Some(-5));
    assert_eq!(
        (hit.hp, hit.kind.as_str(), hit.slot.as_str()),
        (Some(20), "crit", "a2")
    );
    assert_eq!(
        (
            anim.animation.as_str(),
            anim.targets.as_str(),
            anim.fx.as_str()
        ),
        ("Hit", "m:1,m:2", "w")
    );
    assert_eq!(
        [a.as_str(), b.as_str(), c.as_str()],
        ["One", "Two", "Three"]
    );
    assert_eq!(w.room.monsters[&MonMapId(2)].auras.active(5).count(), 1);
}

#[test]
fn null_combat_fields_keep_the_animation_and_aura() {
    let mut w = login();
    let events = send(
        &mut w,
        0,
        r#"{"cmd":"ct","anims":[{"animStr":null,"tInf":"p:8"}],
        "a":[{"cmd":"aura+","tInf":"p:8","aura":{"nam":"Focus","icon":null,"isNew":null}}]}"#,
    );
    let [WorldEvent::Animation(anim)] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(
        (anim.animation.as_str(), anim.targets.as_str()),
        ("", "p:8")
    );
    let aura = w.me().unwrap().auras.active(0).next().unwrap();
    assert_eq!(
        (aura.name.as_str(), aura.icon.as_str(), aura.is_new),
        ("Focus", "", false)
    );
}

#[test]
fn malformed_sections_and_rows_are_isolated_and_redacted() {
    let mut w = login();
    let text = packet(
        r#"{"cmd":"cb","m":{"1":{"intHP":"private"},"2":{"intHP":42}},"a":5,
        "anims":[null,{"msg":"ok"}],"p":{"oak":{"intHP":72}}}"#,
    );
    let events = w.apply(&parse(&text).unwrap(), 0);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, WorldEvent::Malformed(_)))
            .count(),
        3
    );
    assert!(!format!("{events:?}").contains("private"));
    assert_eq!(w.me().unwrap().vitals.hp, Some(72));
    assert_eq!(w.room.monsters[&MonMapId(2)].vitals.hp, Some(42));
    assert!(matches!(
        events.last(),
        Some(WorldEvent::CombatMessage { .. })
    ));
    let text = packet(r#"{"cmd":"addItems","items":[{"ItemID":"bad"},{"ItemID":15,"iQty":1}]}"#);
    assert_eq!(
        w.apply(&parse(&text).unwrap(), 0),
        [WorldEvent::Malformed("ItemID")]
    );
    assert_eq!(w.inventory.temp[0].id, ItemId(15));
}

#[test]
fn one_aura_list_drives_stack_refresh_expiry_and_persistence() {
    let mut w = login();
    send(
        &mut w,
        50,
        r#"{"cmd":"aura+","tInf":"p:8","cInf":"m:2","auras":[{"nam":"Burn","t":"s","dur":2,"stk":4,"cat":"dot","val":7,"icon":"fire","isNew":true}]}"#,
    );
    send(
        &mut w,
        60,
        r#"{"cmd":"aura++","tInf":"p:8","aura":{"nam":"Burn","t":"s","dur":2,"stk":5}}"#,
    );
    send(
        &mut w,
        70,
        r#"{"cmd":"aura=","tInf":"p:8","aura":{"nam":"Burn","stk":0}}"#,
    );
    let aura = w.me().unwrap().auras.active(70).next().unwrap();
    assert_eq!((aura.stacks(), aura.received_ms), (1, 60));
    send(
        &mut w,
        500,
        r#"{"cmd":"aura-","tInf":"p:8","aura":{"nam":"Burn","stk":2}}"#,
    );
    let (burn, remaining) = w.me().unwrap().auras.hud(2400).next().unwrap();
    assert_eq!((burn.stacks(), remaining), (2, Some(100)));
    assert_eq!(w.me().unwrap().auras.active(2500).count(), 0);
    send(
        &mut w,
        2600,
        r#"{"cmd":"aura+","tInf":"p:8","auras":[{"nam":"A","persist":1,"dur":1},{"nam":"B","t":"s","dur":0},{"nam":"C"}]}"#,
    );
    send(
        &mut w,
        2700,
        r#"{"cmd":"aura--","tInf":"p:8","aura":{"nam":"C"}}"#,
    );
    send(
        &mut w,
        2800,
        r#"{"cmd":"aura*","tInf":"p:8","aura":{"nam":"A"}}"#,
    );
    send(
        &mut w,
        2900,
        r#"{"cmd":"aura+p","tInf":"p:8","auras":[{"nam":"Passive"}]}"#,
    );
    assert_eq!(w.me().unwrap().auras.active(9999).count(), 2);
    send(&mut w, 3000, r#"{"cmd":"clearAuras"}"#);
    let auras = &w.me().unwrap().auras;
    assert_eq!(
        auras
            .active(9999)
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["A"]
    );
    assert_eq!(auras.passives.len(), 1);
}

#[test]
fn idle_monsters_clear_auras_and_dead_monsters_ignore_new_ones() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"cb","m":{"1":{"intState":2,"intHP":20}},"a":[{"cmd":"aura+","tInf":"m:1","auras":[{"nam":"Bound"}]}]}"#,
    );
    send(&mut w, 1, r#"{"cmd":"clearAuras"}"#);
    assert_eq!(w.room.monsters[&MonMapId(1)].auras.active(1).count(), 1);
    send(&mut w, 2, "%xt%mtls%-1%1%intState:1%");
    assert_eq!(w.room.monsters[&MonMapId(1)].auras.active(2).count(), 0);
    send(
        &mut w,
        3,
        r#"{"cmd":"ct","m":{"1":{"intState":0}},"a":[{"cmd":"aura+","tInf":"m:1","auras":[{"nam":"Bound"}]}]}"#,
    );
    assert_eq!(w.room.monsters[&MonMapId(1)].auras.active(3).count(), 0);
}

#[test]
fn haste_gcd_and_refunds_match_the_caster_and_action() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"sAct","actions":{"active":[{"ref":"a1","cd":5000,"OldCD":6001},{"ref":"aa","cd":1000}]}}"#,
    );
    send(&mut w, 0, r#"{"cmd":"stu","sta":{"$tha":"0.9","$STR":80}}"#);
    send(&mut w, 0, r#"{"cmd":"stu","sta":{"$STR":90}}"#);
    assert_eq!(w.skills.haste(), 0.5);
    assert_eq!(w.skills.cooldown_ms("a1"), Some(3001));
    w.record_outgoing("gar", &["1", "a1>m:4"], 0);
    assert!(w.skills.ready("aa", 0));
    w.record_outgoing("gar", &["2", "aa>m:4"], 100);
    assert_eq!(w.skills.gcd_until_ms, Some(750));
    send(
        &mut w,
        100,
        r#"{"cmd":"sars","actID":1,"cInf":"p:9","iRes":0}"#,
    );
    send(
        &mut w,
        100,
        r#"{"cmd":"sars","actID":3,"cInf":"p:8","iRes":0}"#,
    );
    assert!(w.skills.cooling("a1", 100));
    send(
        &mut w,
        100,
        r#"{"cmd":"ct","sarsa":[{"actID":1,"cInf":"p:8","iRes":0}]}"#,
    );
    assert!(!w.skills.cooling("a1", 100));
    assert!(!w.skills.ready("a1", 749));
    assert!(w.skills.ready("a1", 750));
    w.record_outgoing("gar", &["4", "a1>m:4"], 750);
    send(
        &mut w,
        780,
        r#"{"cmd":"sars","actID":4,"cInf":"p:8","iRes":0}"#,
    );
    assert!(!w.skills.cooling("a1", 780));
    send(&mut w, 800, r#"{"cmd":"stu","sta":{"$tha":-2}}"#);
    assert_eq!(w.skills.gcd_ms(), 3000);
}

#[test]
fn equipping_a_consumable_updates_the_slot_until_the_skill_reply() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[
        {"ItemID":1,"sType":"Item","sLink":"hp","bEquip":1},
        {"ItemID":2,"sType":"Item","sLink":"mp"}]}"#,
    );
    send(
        &mut w,
        1,
        r#"{"cmd":"sAct","actions":{"active":[
        {"ref":"i1","sArg1":"1","filter":"p","strl":"heal","fx":"fast"},
        {"ref":"aa","auto":true,"lock":1},{"ref":"a1","skillLock":true}]}}"#,
    );
    let skill = &w.skills.active["i1"];
    assert_eq!(skill.item, Some(ItemId(1)));
    assert_eq!(
        (&*skill.filter, &*skill.spell, &*skill.effect),
        ("p", "heal", "fast")
    );
    assert!(w.skills.active["aa"].auto);
    assert!(!w.skills.ready("aa", 1));
    assert!(!w.skills.ready("a1", 1));
    w.record_outgoing("geia", &["mp", "", "2"], 2);
    assert!(!w.inventory.item(ItemId(1)).unwrap().equipped);
    assert!(w.inventory.item(ItemId(2)).unwrap().equipped);
    assert_eq!(w.skills.active["i1"].item, Some(ItemId(2)));
    assert_eq!(w.skills.consumable_pending_since, Some(2));
    send(&mut w, 3, r#"{"cmd":"seia","iRes":1,"o":{"strl":"mana"}}"#);
    assert_eq!(w.skills.active["i1"].spell, "mana");
    assert_eq!(w.skills.active["i1"].item, Some(ItemId(2)));
    assert_eq!(w.skills.consumable_pending_since, None);
}

#[test]
fn item_slot_retains_identity_and_the_cast_cooldown_across_reloads() {
    let mut w = login();
    let skills = r#"{"cmd":"sAct","actions":{"active":[{"ref":"i1","nam":"Potions","desc":"Equip","typ":"i","cd":3000,"mp":5,"range":120}]}}"#;
    send(&mut w, 0, skills);
    w.record_outgoing("gar", &["1", "i1>p:8"], 0);
    send(
        &mut w,
        5,
        r#"{"cmd":"seia","iRes":1,"o":{"nam":"X","typ":"X","ref":"X","desc":"X","cd":500,"mp":12,"tgt":"f","tgtMax":"3","tgtMin":2,"range":220}}"#,
    );
    send(&mut w, 10, skills);
    let s = &w.skills.active["i1"];
    assert_eq!(
        (&*s.name, &*s.kind, &*s.description),
        ("Potions", "i", "Equip")
    );
    assert_eq!(
        (s.cooldown_ms, s.mana, s.range, s.min_targets, s.max_targets),
        (500, 12, 220, 2, 3)
    );
    assert_eq!(w.skills.cooldown_ms("i1"), Some(3000));
    assert!(w.skills.cooling("i1", 2999));
    assert!(!w.skills.cooling("i1", 3000));
    w.record_outgoing("gar", &["2", "i1>p:8"], 3000);
    assert_eq!(w.skills.cooldown_ms("i1"), Some(500));
}

#[test]
fn bank_snapshot_is_guarded_by_mutations_and_session_epoch() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","bankCount":2,"items":[{"ItemID":1,"bCoins":false}]}"#,
    );
    let snapshot = r#"{"cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":"7","sType":"Class"},{"ItemID":9},{"ItemID":"9"}]}"#;
    w.record_outgoing("loadBank", &["All"], 0);
    send(
        &mut w,
        1,
        r#"{"cmd":"bankFromInv","ItemID":1,"bSuccess":1}"#,
    );
    send(&mut w, 2, snapshot);
    assert!(!w.inventory.bank_loaded);
    assert_eq!(w.inventory.bank[0].id, ItemId(1));
    w.record_outgoing("loadBank", &["All"], 3);
    send(&mut w, 4, snapshot);
    assert!(w.inventory.bank_loaded);
    assert_eq!(w.inventory.bank_count, 3);
    assert_eq!(w.inventory.bank.len(), 1);
    assert_eq!(w.inventory.bank[0].id, ItemId(9));
    let old_epoch = w.inventory.bank_epoch();
    let stale = w.inventory.bank.clone();
    w.reset_session();
    assert!(!w.inventory.replace_bank(old_epoch, stale));
    assert!(!w.inventory.bank_loaded && w.inventory.bank.is_empty());
}

#[test]
fn swapping_non_ac_house_and_bag_stacks_counts_both_directions_once() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","bankCount":1,"items":[],"hitems":[{"ItemID":2,"sType":"Floor Item","CharItemID":22}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":3,"sType":"Cape","CharItemID":33}]}"#,
    );
    for (from, to) in [(2, 3), (3, 2)] {
        send(
            &mut w,
            0,
            &format!(r#"{{"cmd":"bankSwapInv","invItemID":{from},"bankItemID":{to}}}"#),
        );
        assert_eq!(w.inventory.bank_count, 1);
        assert_eq!(w.inventory.bank[0].id, ItemId(from));
        assert_eq!(w.inventory.items[0].id, ItemId(to));
    }
    send(
        &mut w,
        0,
        r#"{"cmd":"bankFromInv","bSuccess":false,"ItemID":2}"#,
    );
    assert!(w.inventory.item(ItemId(2)).is_some());
    send(&mut w, 0, r#"{"cmd":"bankToInv","ItemID":"3"}"#);
    assert_eq!(w.inventory.bank_count, 0);
}

#[test]
fn array_and_keyed_grants_resolve_known_stacks_and_route_bank_items() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"addItems","items":[{"ItemID":"5","bTemp":true,"iQty":2,"iQtyNow":999},
        {"ItemID":8,"bTemp":false,"iQty":5},{"ItemID":9,"bTemp":0,"sType":"Class","bBank":1,"iQty":12}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"addItems","items":{"5":{"iQty":3,"iQtyNow":1},"8":{"iQty":4,"iQtyNow":6},"10":{"iQty":7}}}"#,
    );
    assert_eq!(
        w.inventory
            .temp
            .iter()
            .map(|i| (i.id.0, i.qty))
            .collect::<Vec<_>>(),
        [(5, 5), (10, 7)]
    );
    assert_eq!(w.inventory.item(ItemId(8)).unwrap().qty, 6);
    assert_eq!(w.inventory.item(ItemId(9)).unwrap().pool(), InvCat::Class);
    send(&mut w, 0, r#"{"cmd":"loadBank","bitSuccess":1,"items":[]}"#);
    send(
        &mut w,
        0,
        r#"{"cmd":"addItems","items":{"8":{"bBank":1,"iQty":2,"CharItemID":80}}}"#,
    );
    assert!(w.inventory.item(ItemId(8)).is_none());
    assert_eq!((w.inventory.bank[0].qty, w.inventory.bank_count), (8, 1));
    send(
        &mut w,
        0,
        r#"{"cmd":"addItems","items":[{"ItemID":5,"bTemp":0,"iQty":10}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"turnIn","bTemp":true,"sItems":"5:3,10:7"}"#,
    );
    assert_eq!(w.inventory.temp[0].qty, 2);
    assert_eq!(w.inventory.item(ItemId(5)).unwrap().qty, 10);
    send(&mut w, 0, r#"{"cmd":"turnIn","bTemp":0,"sItems":"5:10"}"#);
    assert!(w.inventory.item(ItemId(5)).is_none());
    assert_eq!(w.inventory.temp[0].qty, 2);
}

#[test]
fn pickup_preserves_metadata_and_bank_removal_prefers_item_then_stack() {
    let mut w = login();
    send(&mut w, 0, r#"{"cmd":"loadBank","bitSuccess":1,"items":[]}"#);
    send(
        &mut w,
        0,
        r#"{"cmd":"dropItem","items":[{"ItemID":11,"sName":"Gem","iLvl":9,"EnhLvl":42,"EnhID":8,
        "EnhRty":3,"EnhPatternID":2,"ItemProcID":12,"iRty":4,"iQSIndex":8,"iQSValue":5}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"getDrop","bSuccess":1,"ItemID":"11","CharItemID":"99","iQty":1,"iQtyNow":6,"bBank":1}"#,
    );
    assert!(w.inventory.drops.is_empty());
    let gem = &w.inventory.bank[0];
    assert_eq!(
        (
            gem.name.as_str(),
            gem.level,
            gem.qty,
            gem.rarity,
            gem.quest_slot,
            gem.quest_value
        ),
        ("Gem", 9, 6, 4, 8, 5)
    );
    let enh = gem.enhancement.unwrap();
    assert_eq!(
        (enh.level, enh.rarity, enh.pattern, enh.proc_id),
        (42, 3, 2, Some(12))
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"removeItem","ItemID":11,"CharItemID":123,"bBank":true,"iQtyNow":1}"#,
    );
    assert_eq!(w.inventory.bank[0].qty, 1);
    send(
        &mut w,
        0,
        r#"{"cmd":"removeItem","CharItemID":"99","bBank":1}"#,
    );
    assert!(w.inventory.bank.is_empty());
    assert_eq!(w.inventory.bank_count, 0);
}

#[test]
fn sales_and_removals_use_char_item_id_and_authoritative_quantities() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[{"ItemID":1,"CharItemID":12,"iQty":6},{"ItemID":2,"CharItemID":14,"iQty":3}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"sellItem","CharItemID":"12","ItemID":2,"iQty":2,"intAmount":20,"bCoins":0}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"sellItem","CharItemID":14,"iQty":1,"intAmount":9,"bCoins":1}"#,
    );
    assert_eq!((w.gold, w.coins), (20, 9));
    assert_eq!(w.inventory.items[0].qty, 4);
    assert_eq!(w.inventory.items[1].qty, 2);
    send(
        &mut w,
        0,
        r#"{"cmd":"removeItem","CharItemID":14,"ItemID":1,"iQtyNow":0}"#,
    );
    send(&mut w, 0, r#"{"cmd":"removeItem","CharItemID":12}"#);
    assert_eq!(w.inventory.items.len(), 1);
    assert_eq!(w.inventory.items[0].qty, 3);
}

#[test]
fn costume_and_equipment_are_independent_and_scoped_to_our_uid() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[
        {"ItemID":1,"sES":"he","bEquip":true,"bWear":1},{"ItemID":2,"sES":"he"},
        {"ItemID":3,"sES":"co","bWear":true},{"ItemID":4,"sES":"ba"},{"ItemID":5,"sES":"Weapon"},
        {"ItemID":6,"sType":"Item","sES":"None","bEquip":1},{"ItemID":7,"sType":"Item","sES":"use"}]}"#,
    );
    send(
        &mut w,
        1,
        r#"{"cmd":"equipItem","uid":1,"ItemID":2,"strES":"he"}"#,
    );
    send(
        &mut w,
        2,
        r#"{"cmd":"wearItem","uid":8,"ItemID":2,"strES":"he"}"#,
    );
    assert!(w.inventory.items[0].equipped && !w.inventory.items[0].worn);
    assert!(w.inventory.items[1].worn && !w.inventory.items[1].equipped);
    send(
        &mut w,
        3,
        r#"{"cmd":"equipItem","uid":8,"ItemID":2,"strES":"he"}"#,
    );
    send(&mut w, 3, r#"{"cmd":"equipItem","uid":8,"ItemID":7}"#);
    assert!(!w.inventory.items[0].equipped && w.inventory.items[1].equipped);
    assert!(!w.inventory.items[5].equipped && w.inventory.items[6].equipped);
    send(
        &mut w,
        4,
        r#"{"cmd":"wearLoadout","uid":8,"costume":{"ba":{"ItemID":"4"},"Weapon":{"ItemID":5}}}"#,
    );
    assert_eq!(
        w.inventory
            .items
            .iter()
            .filter(|i| i.worn)
            .map(|i| i.id.0)
            .collect::<Vec<_>>(),
        [4, 5]
    );
    send(&mut w, 5, r#"{"cmd":"unwearItem","uid":8,"sES":"ba"}"#);
    assert!(!w.inventory.items[3].worn && w.inventory.items[4].worn);
}

#[test]
fn pools_have_independent_caps_and_keep_the_zero_quantity_resource_slot() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"initUserData","uid":8,"data":{"strUsername":"oak","iBagSlots":1,"iHouseSlots":1}}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[{"ItemID":45739,"sType":"Resource","iQty":1,"iStk":3},
        {"ItemID":2,"sType":"Item","sMeta":" 42 "},{"ItemID":3,"sType":"Guild"}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"dropItem","items":[{"ItemID":4,"sType":"Class","bHouse":1},{"ItemID":5,"sType":"Note"},
        {"ItemID":6,"sType":"Wall Item"},{"ItemID":7,"sType":"Sword"},{"ItemID":8,"sType":"Item","sMeta":"4 2"}]}"#,
    );
    let inv = &w.inventory;
    assert_eq!(inv.items[1].pool(), InvCat::Bag);
    assert_eq!(inv.items[2].pool(), InvCat::House);
    assert!(inv.items[2].in_house());
    assert!(!inv.drops[0].in_house());
    assert_eq!(inv.drops[4].pool(), InvCat::Misc);
    assert!(inv.has_space(&inv.drops[0], None));
    assert!(inv.has_space(&inv.items[0], None));
    assert!(!inv.has_space(&inv.drops[1], Some(ItemId(45739))));
    assert!(!inv.has_space(&inv.drops[2], Some(ItemId(2))));
    assert!(inv.has_space(&inv.drops[2], Some(ItemId(3))));
    assert!(inv.has_space(&inv.drops[3], Some(ItemId(2))));
    send(&mut w, 0, r#"{"cmd":"turnIn","sItems":"45739:1"}"#);
    assert_eq!(w.inventory.item(ItemId(45739)).unwrap().qty, 0);
    assert!(!w.inventory.has_space(&w.inventory.drops[1], None));
}

#[test]
fn shop_requirements_and_coin_purchase_times_survive_stacking() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[{"ItemID":6,"iHrs":"2.5",
        "tPurchase":"1000","bWear":0,"EnhID":4,"EnhPatternID":"7","bCoins":1}]}"#,
    );
    let item = w.inventory.item(ItemId(6)).unwrap();
    assert!(item.wearable && !item.worn);
    assert_eq!(item.enhancement.unwrap().pattern, 7);
    assert_eq!(
        (item.purchase_hours, item.purchased_at_ms),
        (Some(2.5), Some(1000))
    );
    send(
        &mut w,
        1,
        r#"{"cmd":"loadShop","shopinfo":{"ShopID":4,"sField":"id0","iIndex":"7",
        "bLimited":1,"bHouse":true,"items":[{"ItemID":6,"ShopItemID":15,"bCoins":1,
        "sQuest":"Temple","sReqQuests":"1,2","bStaff":1,"bUpg":1,"FactionID":"5","sFaction":"Good","iReqRep":"900",
        "iClass":17,"iReqCP":"420","PatternID":7,"ItemProcID":"11",
        "turnin":[{"ItemID":12,"sName":"Seed","iQty":2}]}]}}"#,
    );
    let shop = w.shop.as_ref().unwrap();
    assert_eq!((&*shop.field, shop.index), ("id0", 7));
    assert!(shop.merge && shop.house && shop.limited);
    let row = &shop.items[0];
    assert!(row.staff && row.item.member);
    assert_eq!(row.required_quest, "Temple");
    assert_eq!(row.required_quests, "1,2");
    assert_eq!(
        (row.faction, &*row.faction_name, row.required_rep),
        (Some(FactionId(5)), "Good", 900)
    );
    assert_eq!((row.class, row.required_cp), (Some(ItemId(17)), 420));
    assert_eq!((row.pattern, row.proc_id), (Some(7), Some(11)));
    assert_eq!(row.turn_in[0].name, "Seed");
    w.record_outgoing("buyItem", &["6", "4", "15", "1"], 2000);
    send(
        &mut w,
        2100,
        r#"{"cmd":"buyItem","bitSuccess":1,"ItemID":6,"iQty":1}"#,
    );
    let item = w.inventory.item(ItemId(6)).unwrap();
    assert_eq!(item.qty, 2);
    assert_eq!(
        (item.purchase_hours, item.purchased_at_ms),
        (Some(0.0), Some(2100))
    );
}

#[test]
fn an_unidentified_failure_allows_retries_and_keeps_late_purchase_replies() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadShop","shopinfo":{"ShopID":4,"items":[
        {"ItemID":6,"ShopItemID":15},{"ItemID":7,"ShopItemID":16}]}}"#,
    );
    w.record_outgoing("buyItem", &["6", "4", "15"], 1);
    w.record_outgoing("buyItem", &["7", "4", "16"], 2);
    assert!(w.purchase_pending(2));
    send(&mut w, 3, r#"{"cmd":"buyItem","bitSuccess":0}"#);
    assert!(!w.purchase_pending(3));
    assert_eq!(
        send(
            &mut w,
            4,
            r#"{"cmd":"buyItem","ItemID":7,"bitSuccess":1,"iQty":1}"#
        ),
        [WorldEvent::Purchased(ItemId(7))]
    );
    assert_eq!(
        send(&mut w, 5, r#"{"cmd":"buyItem","bitSuccess":1,"iQty":1}"#),
        [WorldEvent::Purchased(ItemId(6))]
    );
}

#[test]
fn bundled_purchase_combines_token_and_turn_in_and_keeps_the_pending_listing() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadHairShop","HairShopID":"21","items":[]}"#,
    );
    assert_eq!(w.hair_shop, Some(ShopId(21)));
    send(
        &mut w,
        0,
        r#"{"cmd":"initUserData","uid":8,"data":{"strUsername":"oak","iBagSlots":1}}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[{"ItemID":29749,"sType":"Item","iQty":10}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"loadShop","shopinfo":{"ShopID":4,"items":[{"ItemID":29576,"ShopItemID":15,
        "sName":"Bundle","sType":"Note","iQty":2,"iQtyRemain":12,"iCost":250,"TokID":29749,"TokQty":3,
        "turnin":[{"ItemID":29749,"iQty":2}],"iQSindex":8,"iQSvalue":9,"EnhID":55}]}}"#,
    );
    let row = &w.shop.as_ref().unwrap().items[0];
    assert_eq!(row.requirements(1)[&ItemId(29749)], 5);
    assert_eq!(row.requirements(4)[&ItemId(29749)], 10);
    assert_eq!(row.remaining, 12);
    assert!(!w.inventory.has_space_for_purchase(row, 2));
    assert!(w.inventory.has_space_for_purchase(row, 4));
    w.record_outgoing("buyItem", &["29576", "4", "15", "4"], 1);
    send(
        &mut w,
        2,
        r#"{"cmd":"loadShop","shopinfo":{"ShopID":5,"items":[]}}"#,
    );
    send(&mut w, 3, r#"{"cmd":"balance","intGold":93482663}"#);
    send(&mut w, 4, r#"{"cmd":"turnIn","sItems":"29749:10"}"#);
    let invalid = packet(r#"{"cmd":"buyItem","bitSuccess":1,"ItemID":"bad"}"#);
    assert_eq!(
        w.apply(&parse(&invalid).unwrap(), 4),
        [WorldEvent::Malformed("ItemID")]
    );
    send(&mut w, 4, "%xt%warning%-1%Please slow down!%");
    let bought = r#"{"cmd":"buyItem","bitSuccess":1,"ItemID":29576,"CharItemID":12,"iQty":4}"#;
    assert_eq!(
        send(&mut w, 5, bought),
        [WorldEvent::Purchased(ItemId(29576))]
    );
    assert!(send(&mut w, 6, bought).is_empty());
    assert_eq!(w.gold, 93_481_663);
    assert!(w.inventory.item(ItemId(29749)).is_none());
    let item = w.inventory.item(ItemId(29576)).unwrap();
    assert_eq!(
        (
            item.qty,
            item.name.as_str(),
            item.quest_slot,
            item.quest_value
        ),
        (4, "Bundle", 8, 9)
    );
    assert_eq!(item.enhancement.unwrap().id, 55);
}

#[test]
fn enhancement_charges_once_for_all_targets_and_local_replacement_clears_proc() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"updateGoldCoins","intGold":1000,"intCoins":12}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[{"ItemID":1},{"ItemID":2}]}"#,
    );
    send(
        &mut w,
        0,
        r#"{"cmd":"enhanceItemShop","bSuccess":true,"ItemIDs":["1",2],"EnhID":9,"EnhPID":5,
        "EnhLvl":14,"EnhRty":3,"EnhDPS":42,"EnhRng":11,"ProcID":12,"iCost":120}"#,
    );
    for i in &w.inventory.items {
        let e = i.enhancement.unwrap();
        assert_eq!(
            (
                e.id, e.pattern, e.level, e.rarity, e.dps, e.range, e.proc_id
            ),
            (9, 5, 14, 3, 42, 11, Some(12))
        );
    }
    send(
        &mut w,
        0,
        r#"{"cmd":"enhanceItemLocal","ItemID":1,"EnhID":10,"EnhPID":3,"iCost":99}"#,
    );
    assert_eq!(w.inventory.items[0].enhancement.unwrap().proc_id, None);
    assert_eq!(w.inventory.items[1].enhancement.unwrap().proc_id, Some(12));
    assert_eq!((w.gold, w.coins), (880, 12));
}

#[test]
fn quest_requirements_use_quantities_separate_from_metadata_and_keep_reward_groups() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"getQuests2","quests":{"12":{"iSlot":102,"iValue":3,"sField":"id0","iIndex":7,
        "sMeta":"email","bStaff":true,"bGuild":1,"iLvl":40,"bOnce":1,"bUpg":true,"FactionID":"6","iReqRep":80,"iClass":5,"iReqCP":9,
        "reqd":[{"ItemID":3,"iQty":7}],"oReqd":{"3":{"sName":"Key","iQty":1,"bTemp":true}},
        "reward":[{"ItemID":4,"iQty":3,"iRate":0.75,"iType":2}],
        "oRewards":{"itemsS":[{"ItemID":2}],"itemsC":{"4":{"sName":"Choice"}},
        "itemsR":{"6":{"ItemID":6}},"itemsrand":[{"ItemID":7}]}},
        "13":{"oRewards":{"itemsS":{},"itemsC":{},"itemsR":[],"itemsrand":{}}}}}"#,
    );
    let q = &w.quests[&QuestId(12)];
    assert_eq!(
        (
            q.required[0].name.as_str(),
            q.required[0].qty,
            q.required[0].temp
        ),
        ("Key", 7, true)
    );
    assert!(q.member && q.once && q.staff && q.guild);
    assert_eq!(q.meta, "email");
    assert_eq!(
        (q.required_cp, q.required_rep, q.class, q.index),
        (9, 80, Some(ItemId(5)), 7)
    );
    let r = &q.rewards;
    assert_eq!(
        (
            r.guaranteed[0].id,
            r.chosen[0].id,
            r.rolled[0].id,
            r.random[0].id
        ),
        (ItemId(2), ItemId(4), ItemId(6), ItemId(7))
    );
    assert_eq!(r.entries[0].rate, 0.75);
    assert!(w.quests[&QuestId(13)].rewards.chosen.is_empty());
    w.record_outgoing("acceptQuest", &["12"], 0);
    assert!(w.accepted_quests.is_empty());
    send(
        &mut w,
        1,
        r#"{"cmd":"acceptQuest","QuestID":12,"bSuccess":1}"#,
    );
    send(
        &mut w,
        2,
        r#"{"cmd":"addGoldExp","intGold":150,"bonusGold":50,"intExp":20,"bonusExp":10}"#,
    );
    send(
        &mut w,
        3,
        r#"{"cmd":"ccqr","QuestID":12,"bSuccess":1,"rewardObj":{"intGold":150,"intExp":20}}"#,
    );
    assert!(w.accepted_quests.is_empty());
    assert_eq!((w.gold, w.exp), (150, 20));
}

#[test]
fn quest_pages_are_base36_and_achievement_masks_cover_the_high_bit() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"initUserData","uid":8,"data":{"strUsername":"oak","strQuests":"0a","strQuests2":"b","ia1":2}}"#,
    );
    assert_eq!(w.progress.value(1), Some(10));
    assert_eq!(w.progress.value(100), Some(11));
    send(
        &mut w,
        0,
        r#"{"cmd":"updateQuest","iIndex":104,"iValue":35}"#,
    );
    assert_eq!(w.progress.strings[&1], "b000Z");
    send(
        &mut w,
        0,
        r#"{"cmd":"updateQuest","iIndex":104,"iValue":36}"#,
    );
    assert_eq!(w.progress.value(104), Some(0));
    send(
        &mut w,
        0,
        r#"{"cmd":"setAchievement","field":"ia1","index":31,"value":1}"#,
    );
    assert_eq!(w.progress.achievements["ia1"], 0x8000_0002);
    assert!(w.progress.achievement("ia1", 31));
    let invalid = packet(r#"{"cmd":"setAchievement","field":"ia1","index":32,"value":1}"#);
    assert_eq!(
        w.apply(&parse(&invalid).unwrap(), 0),
        [WorldEvent::Malformed("index")]
    );
    assert!(!w.progress.achievement("ia1", 32));
}

#[test]
fn clock_drives_boost_expiry_without_polling() {
    let mut w = login();
    let clock = ManualClock::new(1234);
    send(
        &mut w,
        clock.now_ms(),
        r#"{"cmd":"xpboost","op":"+","iSecsLeft":"10"}"#,
    );
    clock.advance(3000);
    assert_eq!(
        w.boosts.remaining_ms(Boost::Experience, clock.now_ms()),
        7000
    );
    clock.set(11_234);
    assert_eq!(w.boosts.remaining_ms(Boost::Experience, clock.now_ms()), 0);
    send(
        &mut w,
        clock.now_ms(),
        r#"{"cmd":"gboost","op":"+","iSecsLeft":80}"#,
    );
    send(&mut w, clock.now_ms(), r#"{"cmd":"gboost","op":"-"}"#);
    assert_eq!(w.boosts.remaining_ms(Boost::Gold, clock.now_ms()), 0);
    w.reset_session();
    assert!(w.uid.is_none() && w.room.players.is_empty());
}

#[test]
fn combat_handles_escaped_keys_and_delimiters_inside_strings() {
    let mut w = login();
    let events = send(
        &mut w,
        0,
        r#"{
        "cmd": "ct", "extra": [{"unknown":{"a":["m",":,{}","\\\""]}}],
        "\u006d": {"\u0037": {"intState":2, "intHP":99}},
        "p": {"O\u0061k": {"intHP":123}},
        "anims": [{"msg":["A, \"B\": [C]","unusually long message — { nested } \\","🌱"],"animStr":"a,b"}],
        "a": [{"cmd":"aura+","tInf":"m:7","auras":[{"nam":"A,{B}","t":"s","dur":1}]}]
    }"#,
    );
    assert_eq!(w.me().unwrap().vitals.hp, Some(123));
    let monster = &w.room.monsters[&MonMapId(7)];
    assert_eq!(monster.vitals.hp, Some(99));
    assert_eq!(
        monster.auras.active(0).next().unwrap().name.as_str(),
        "A,{B}"
    );
    let messages = events
        .iter()
        .filter_map(|e| match e {
            WorldEvent::CombatMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            "A, \"B\": [C]",
            "unusually long message — { nested } \\",
            "🌱"
        ]
    );
}

#[test]
fn banked_grants_invalidate_unloaded_snapshots_without_guessing_the_count() {
    let mut w = login();
    send(
        &mut w,
        0,
        r#"{"cmd":"loadInventoryBig","items":[],"bankCount":1}"#,
    );
    let grant = r#"{"cmd":"addItems","items":{"42":{"bBank":true,"iQty":4,"iQtyNow":15}}}"#;
    for _ in 0..2 {
        let epoch = w.inventory.bank_epoch();
        send(&mut w, 0, grant);
        assert!(!w.inventory.replace_bank(epoch, vec![]));
        assert!(w.inventory.bank.is_empty() && w.inventory.temp.is_empty());
        assert_eq!(w.inventory.bank_count, 1);
    }
    send(
        &mut w,
        1,
        r#"{"cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":42,"sName":"Gem","iQty":12}]}"#,
    );
    send(&mut w, 2, grant);
    assert_eq!(w.inventory.bank[0].qty, 15);
    assert_eq!(w.inventory.bank_count, 1);
}

#[test]
fn a_malformed_inventory_section_keeps_the_other_sections_usable() {
    let mut w = login();
    let text = packet(
        r#"{"cmd":"loadInventoryBig","items":false,"hitems":[{"ItemID":9,"sType":"House"}],
        "bankCount":5,"factions":[{"FactionID":3,"sName":"Grove","iRep":70}]}"#,
    );
    assert_eq!(
        w.apply(&parse(&text).unwrap(), 0),
        [WorldEvent::Malformed("items")]
    );
    assert!(!w.inventory.loaded);
    assert_eq!(w.inventory.item(ItemId(9)).unwrap().pool(), InvCat::House);
    assert_eq!(w.inventory.factions[0].rep, 70);
    assert_eq!(w.inventory.bank_count, 5);
}
