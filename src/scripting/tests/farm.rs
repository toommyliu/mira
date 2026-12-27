use std::rc::Rc;

use super::{Duration, Folder, Outcome, json, start_forwarding};
use crate::{
    army::Armies,
    bridge::Value,
    domain::{
        inventory::{self, ItemQuery},
        roster::Roster,
        testing::{FakeLoader, packet, readiness, value},
    },
    scripting::{Calls, GameSession, answer},
    session::Session,
    worker::LocalTasks,
};

#[tokio::test]
async fn regular_farm_uses_flash_for_combat_and_finishes_on_confirmed_pickup() {
    let flash = Rc::new(FakeLoader::new(|callback, args| {
        Ok(match callback {
            "player.getReadiness" => readiness(true, true, true),
            "player.hasAvatar" => Value::Bool(true),
            "player.getCell" => "Enter".into(),
            "world.getMonsters" => value(json!([{
                "monMapId": 7, "name": "Skeleton Warrior", "cell": "Enter", "available": true
            }])),
            "combat.engageMonster" => {
                assert_eq!(args[..2], ["Enter".into(), Value::Number(7.0)]);
                value(json!({"skills": [null, {"castable": true}]}))
            }
            "combat.useSkill" => Value::Bool(true),
            "combat.cancelTarget" | "drops.getItem" => Value::Null,
            "drops.accept" => {
                assert_eq!(args, [value(json!({"name": "Bone Dust"}))]);
                Value::Number(50.0)
            }
            other => panic!("unexpected Flash call {other} {args:?}"),
        })
    }));
    let game = Rc::new(GameSession {
        bridge: Session::with_loader(flash.clone()),
        logins: Default::default(),
        armies: Armies::new(Default::default()),
        roster: Roster::default().seat().viewer(),
        counter_attacks: Default::default(),
        cooldown: Default::default(),
        profiles: tokio::sync::watch::channel(Default::default()).1,
    });
    let publish = |body| game.bridge.publish_for_test(packet(body));
    let dust = ItemQuery::Name("Bone Dust".into());
    let quantity = || inventory::quantity(&game.bridge, &dust).unwrap();
    publish(json!({"cmd": "loadInventoryBig", "items": [{
        "ItemID": 50, "CharItemID": 54, "sName": "Bone Dust", "sType": "Resource", "iQty": 4
    }]}));
    assert_eq!(quantity(), 4);

    let folder = Folder::new(&[("main.ts", include_str!("../../../examples/farm.ts"))]);
    let (started, messages) = start_forwarding(&folder);
    let local = LocalTasks::new(|task| {
        task.run();
    });
    let mut calls = Calls::new(local, Default::default());
    while flash.count("combat.engageMonster") == 0 {
        let message = messages.recv_timeout(Duration::from_secs(10)).unwrap();
        calls.handle(message, |call, state| answer(game.clone(), state, call));
    }
    assert_eq!(flash.count("combat.useSkill"), 1);
    publish(json!({"cmd": "dropItem", "items": {
        "50": {"ItemID": 50, "sName": "Bone Dust", "iQty": 1}
    }}));
    assert_eq!(flash.count("drops.accept"), 1);
    assert_eq!(quantity(), 4);
    assert_eq!(flash.count("combat.cancelTarget"), 0);

    publish(json!({"cmd": "getDrop", "bSuccess": 1, "ItemID": 50, "CharItemID": 54}));
    assert_eq!(quantity(), 5);
    assert_eq!(flash.count("combat.cancelTarget"), 1);
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["holding 5 Bone Dust"]);
}
