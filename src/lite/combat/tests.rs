use mira_protocol::{EntityId, ItemId};
use serde_json::json;
use tokio::time::advance;

use super::*;
use crate::bridge::{from_json, to_json};

#[derive(Default)]
struct Game {
    world: World,
    combat: Combat,
    sent: Vec<String>,
}

impl Game {
    fn ready() -> Self {
        let mut game = Self::default();
        game.world.identify(EntityId(7), "Hero");
        game.packet("moveToArea", json!({
            "areaId":42, "areaName":"battleunderb-1",
            "uoBranch":[{"entID":7, "strUsername":"Hero", "strFrame":"Enter", "intHP":950,
                         "intHPMax":1000, "intState":1, "intMP":50, "intMPMax":100},
                        {"entID":9, "strUsername":"Friend", "strFrame":"r2", "intHP":321,"intHPMax":500}],
            "mondef":[{"MonID":"6", "strMonName":"Skeleton Warrior", "sRace":"Undead"}],
            "monmap":[{"MonMapID":1, "strFrame":"r2", "bRed":1},
                      {"MonMapID":2, "strFrame":"r2"}, {"MonMapID":3, "strFrame":"r2"}],
            "monBranch":[{"MonMapID":1,"MonID":6,"intHP":100,"intHPMax":600,"intState":1},
                         {"MonMapID":2,"MonID":6,"intHP":600,"intHPMax":600,"intState":1},
                         {"MonMapID":3,"MonID":6,"intHP":10,"intHPMax":600,"intState":0}]
        }));
        game.packet(
            "initUserData",
            json!({"uid":7,"data":{"CharID":700,"iCP":1000}}),
        );
        game.packet(
            "sAct",
            json!({"actions":{"active":[
                {"ref":"aa","cd":2000,"mp":-10,"tgt":"h"},
                {"ref":"a1","nam":"Strike","cd":4000,"mp":10,"tgtMax":2,"tgt":"h","filter":"undead"},
                {"ref":"a2","cd":3000,"mp":10,"tgt":"s"},
                {"ref":"a3","cd":4000,"mp":60,"tgt":"h"},
                {"ref":"a4","cd":2000,"tgt":"h","isOK":false},
                {"ref":"i1","tgt":"s","cd":60000}
            ]}}),
        );
        game.world.map_file = Some(mira_protocol::map::MapFile { cells: vec![] });
        game.packet("stu", json!({"sta":{"$tha":0.8,"$cmc":1}}));
        game
    }

    fn packet(&mut self, cmd: &str, body: Json) {
        self.world.apply(cmd, &body, now());
        self.combat
            .observe(&mut self.world, cmd, &body, |packet| {
                self.sent.push(packet);
                Ok(())
            })
            .unwrap();
    }

    fn call(&mut self, callback: &str, args: Json) -> Json {
        let Value::List(args) = from_json(args) else {
            panic!()
        };
        let result = self
            .combat
            .call(&mut self.world, callback, &args, |packet| {
                self.sent.push(packet);
                Ok(())
            })
            .unwrap_or_else(|| panic!("unsupported {callback}"))
            .unwrap();
        to_json(result)
    }

    fn tick(&mut self) -> Vec<String> {
        self.combat
            .tick(&mut self.world, |packet| {
                self.sent.push(packet);
                Ok(())
            })
            .unwrap();
        std::mem::take(&mut self.sent)
    }

    fn jump(&mut self) {
        self.call("player.jump", json!(["r2", "Left"]));
        assert_eq!(
            std::mem::take(&mut self.sent),
            [
                "%xt%zm%moveToCell%42%r2%Left%",
                "%xt%zm%retrieveUserDatas%42%9%",
                "%xt%zm%aggroMon%42%1%",
            ]
        );
    }

    fn start_auto_with_warnings(&mut self) {
        self.jump();
        self.call("combat.attackMonster", json!([{"monsterMapId":2}]));
        self.expect_auto(0);
        for _ in 0..2 {
            self.packet(
                "warning",
                json!(["warning", -1, "You're casting too soon!"]),
            );
        }
    }

    fn expect_auto(&mut self, action: u8) {
        assert_eq!(self.tick(), [format!("%xt%zm%gar%1%{action}%aa>m:2%wvz%")]);
    }

    async fn acknowledge(&mut self, action: u8) {
        advance(Duration::from_millis(50)).await;
        self.packet("sars", json!({"actID":action,"iRes":1,"cInf":"p:7"}));
    }
}

#[tokio::test(start_paused = true)]
async fn farm_jump_engage_and_cast_use_only_living_targets_in_the_new_cell() {
    let mut game = Game::ready();
    assert_eq!(
        game.call("combat.attackMonster", json!([{"name":"*"}])),
        false
    );
    assert_eq!(game.combat.deadline(), None);
    game.jump();
    let snapshot = game.call(
        "combat.engageMonster",
        json!(["r2", 2, true, false, false, true, 30]),
    );
    assert_eq!(snapshot["hp"], 950.0);
    assert_eq!(snapshot["allies"][0]["hp"], 321.0);
    assert!(snapshot["skills"][0].is_null());
    assert_eq!(snapshot["skills"][1]["castable"], true);
    assert_eq!(snapshot["skills"][3]["castable"], false);
    assert_eq!(snapshot["skills"][4]["castable"], false);
    assert_eq!(
        game.call("combat.useSkill", json!(["1", null, false])),
        true
    );
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%a1>m:2,a1>m:1%wvz%"]);
    assert_eq!(
        game.combat.deadline(),
        Some(now() + Duration::from_millis(300))
    );
    advance(Duration::from_millis(100)).await;
    game.packet(
        "ct",
        json!({"sara":[{"iRes":1,"actionResult":{"actID":0,"cInf":"p:7"}}]}),
    );
    assert_eq!(
        game.call("combat.getSkillCooldownRemaining", json!([1])),
        1950.0
    );
    assert_eq!(
        game.call("combat.getSkillCooldownRemaining", json!([2])),
        650.0
    );
    assert!(game.tick().is_empty());
    advance(Duration::from_millis(200)).await;
    assert_eq!(game.tick(), ["%xt%zm%gar%1%1%aa>m:2%wvz%"]);
    assert!(game.tick().is_empty());
    advance(Duration::from_millis(400)).await;
    game.packet(
        "ct",
        json!({"sarsa":[{"actID":"1","cInf":"p:7","iRes":"1"}]}),
    );
    assert_eq!(
        game.combat.deadline(),
        Some(now() + Duration::from_millis(900))
    );
    game.packet("ct", json!({"m":{"2":{"intHP":0,"intState":0}}}));
    assert!(game.world.target().is_none());
    assert_eq!(game.combat.deadline(), None);
    assert!(game.tick().is_empty());
}

#[tokio::test(start_paused = true)]
async fn foreign_replies_do_not_release_a_skill_and_rejection_rolls_back_only_its_own_cooldown() {
    let mut game = Game::ready();
    assert_eq!(game.call("combat.useSkill", json!(["2"])), true);
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%a2>p:7%wvz%"]);
    game.packet("sars", json!({"actID":0,"cInf":"p:8","iRes":0}));
    game.packet("sars", json!({"actID":1,"cInf":"p:7","iRes":0}));
    assert_eq!(
        game.call("combat.getSkillCooldownRemaining", json!([2])),
        1500.0
    );
    game.packet(
        "ct",
        json!({"sara":[{"iRes":0,"actID":0,"actionResult":{"cInf":"p:7"}}]}),
    );
    assert_eq!(
        game.call("combat.getSkillCooldownRemaining", json!([2])),
        750.0
    );
    assert_eq!(game.combat.deadline(), None);
    advance(Duration::from_millis(750)).await;
    assert_eq!(game.call("combat.useSkill", json!(["2"])), true);
    assert_eq!(game.tick(), ["%xt%zm%gar%1%1%a2>p:7%wvz%"]);
    advance(Duration::from_secs(10)).await;
    assert!(game.tick().is_empty());
    assert_eq!(game.call("combat.canUseSkill", json!([2])), true);
    assert_eq!(game.combat.deadline(), None);
}

#[tokio::test(start_paused = true)]
async fn auto_waits_for_disables_and_stops_on_cancel_even_with_a_pending_reply() {
    let mut game = Game::ready();
    game.jump();
    game.packet(
        "aura+",
        json!({"tInf":"p:7","auras":[{"nam":"Daze","cat":"stun","t":"s","dur":3,"isNew":true}]}),
    );
    assert_eq!(
        game.call(
            "combat.attackMonster",
            json!([{"name":" SKELETON WARRIOR "}])
        ),
        true
    );
    assert!(game.tick().is_empty());
    assert_eq!(game.combat.deadline(), Some(now() + Duration::from_secs(3)));
    game.packet("aura-", json!({"tInf":"p:7","aura":{"nam":"Daze"}}));
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%aa>m:1%wvz%"]);
    game.call("combat.cancelAutoAttack", json!([]));
    assert_eq!(game.world.target().unwrap().id, MonMapId(1));
    game.packet("sars", json!({"cInf":"p:7","actID":0,"iRes":1}));
    assert_eq!(game.combat.deadline(), None);
    game.call("combat.cancelTarget", json!([]));
    assert!(game.world.target().is_none());
}

#[tokio::test(start_paused = true)]
async fn repeated_death_packets_schedule_one_respawn_and_the_reply_moves_to_spawn() {
    let mut game = Game::ready();
    game.jump();
    game.call("world.setSpawnPoint", json!([null, null]));
    game.packet("ct", json!({"p":{"Hero":{"intHP":0,"intState":0}}}));
    advance(Duration::from_secs(9)).await;
    game.packet("uotls", json!(["uotls", "42", "hero", "intState:0"]));
    assert!(game.tick().is_empty());
    advance(Duration::from_secs(1)).await;
    assert_eq!(game.tick(), ["%xt%zm%resPlayerTimed%42%7%"]);
    assert_eq!(game.combat.deadline(), None);
    game.packet("resTimed", json!(["resTimed", "42"]));
    assert_eq!(game.tick(), ["%xt%zm%moveToCell%42%r2%Left%"]);
    assert!(game.world.dead());
    game.packet(
        "uotls",
        json!({"unm":"Hero","o":{"intHP":1000,"intState":1}}),
    );
    assert!(game.world.alive());
    assert_eq!(game.combat.deadline(), None);
}

#[tokio::test(start_paused = true)]
async fn unsuccessful_sends_do_not_commit_a_move_or_consume_a_skill() {
    let mut game = Game::ready();
    for (callback, args) in [
        ("player.jump", json!(["r2", "Left"])),
        ("combat.useSkill", json!(["2"])),
    ] {
        let Value::List(args) = from_json(args) else {
            panic!()
        };
        assert_eq!(
            game.combat.call(&mut game.world, callback, &args, |_| Err(
                BridgeError::Stopped
            )),
            Some(Err(BridgeError::Stopped))
        );
    }
    assert_eq!(
        game.world.location(),
        Some(("battleunderb", "Enter", "Spawn"))
    );
    assert_eq!(game.call("combat.useSkill", json!(["2"])), true);
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%a2>p:7%wvz%"]);
}

#[tokio::test(start_paused = true)]
async fn blocked_auto_waits_for_a_new_target_event_and_a_death_ends_the_fight() {
    let mut game = Game::ready();
    game.jump();
    game.packet(
        "sAct",
        json!({"actions":{"active":[
            {"ref":"aa", "tgt":"h","cd":1500,"tgtMin":3,"tgtMax":3}
        ]}}),
    );
    game.call("combat.attackMonster", json!([{"monsterMapId":2}]));
    assert!(game.tick().is_empty());
    assert_eq!(game.combat.deadline(), None);
    game.packet("respawnMon", json!(["respawnMon", 42, "3"]));
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%aa>m:2,aa>m:1,aa>m:3%wvz%"]);
    game.packet("cb", json!({"m":{"2":{"intHP":0}}}));
    let snapshot = game.call(
        "combat.engageMonster",
        json!(["r2", 2, false, false, false, false, 30]),
    );
    assert_eq!(snapshot, json!({"interrupted":true}));
    assert!(game.world.target().is_none());
}

#[tokio::test(start_paused = true)]
async fn named_locks_block_only_the_affected_slot_and_backoff_applies_to_auto() {
    let mut game = Game::ready();
    game.jump();
    game.packet(
        "aura+",
        json!({"tInf":"p:7","auras":[
            {"nam":"Skill Locked", "val":"Strike", "isNew":true, "t":"s","dur":1}
        ]}),
    );
    let snapshot = game.call(
        "combat.engageMonster",
        json!(["r2", 1, true, false, false, false, 6]),
    );
    assert_eq!(snapshot["skills"][1]["castable"], false);
    assert_eq!(snapshot["skills"][2]["castable"], true);
    assert_eq!(game.call("combat.useSkill", json!(["2"])), true);
    game.packet(
        "warning",
        json!(["warning", -1, "You're casting too soon!"]),
    );
    assert_eq!(
        game.combat.deadline(),
        Some(now() + Duration::from_millis(600))
    );
    advance(Duration::from_millis(600)).await;
    assert_eq!(
        game.tick(),
        ["%xt%zm%gar%1%0%a2>p:7%wvz%", "%xt%zm%gar%1%1%aa>m:1%wvz%"]
    );
    advance(Duration::from_millis(1000)).await;
    assert_eq!(game.call("combat.canUseSkill", json!([1])), true);
}

#[tokio::test(start_paused = true)]
async fn repeated_autos_leave_time_to_heal_after_casting_warnings() {
    let mut game = Game::ready();
    game.start_auto_with_warnings();
    for (auto, heal) in [(0, 1), (2, 3)] {
        game.acknowledge(auto).await;
        assert_eq!(
            game.call("combat.getSkillCooldownRemaining", json!([2])),
            1250.0
        );
        advance(Duration::from_millis(1249)).await;
        assert_eq!(game.call("combat.canUseSkill", json!([2])), false);

        advance(Duration::from_millis(1)).await;
        assert!(game.tick().is_empty());
        assert_eq!(game.call("combat.useSkill", json!(["2"])), true);
        assert_eq!(
            game.combat.deadline(),
            Some(now() + Duration::from_millis(900))
        );
        assert_eq!(game.tick(), [format!("%xt%zm%gar%1%{heal}%a2>p:7%wvz%")]);
        game.acknowledge(heal).await;
        advance(Duration::from_millis(850)).await;
        game.expect_auto(heal + 1);
    }
}

#[tokio::test(start_paused = true)]
async fn reengaging_keeps_the_auto_backoff_until_it_decays() {
    let mut game = Game::ready();
    game.start_auto_with_warnings();
    for (action, remaining) in [(0, 1550), (1, 1250), (2, 950)] {
        game.acknowledge(action).await;
        game.call("combat.cancelAutoAttack", json!([]));
        assert_eq!(game.combat.deadline(), None);
        game.call("combat.attackMonster", json!([{"monsterMapId":2}]));
        assert_eq!(
            game.combat.deadline(),
            Some(now() + Duration::from_millis(remaining))
        );
        advance(Duration::from_secs(60)).await;
        game.expect_auto(action + 1);
    }
}

#[tokio::test(start_paused = true)]
async fn an_item_swap_keeps_the_accepted_scroll_cooldown_and_matches_the_action_id() {
    let mut game = Game::ready();
    game.jump();
    game.world
        .character
        .set_consumable(Some(ItemId(101)), now());
    assert_eq!(
        game.call("combat.getConsumableSkillItem", json!([])),
        json!({"itemId":101.0,"ready":false})
    );
    game.packet("seia", json!({"iRes":"1","o":{"cd":4000,"tgt":"h","mp":0}}));
    let cast = |id| json!([{"monsterMapId":1}, id]);
    assert_eq!(
        game.call("combat.castConsumableOnMonster", cast(102)),
        Json::Null
    );
    assert_eq!(
        game.call("combat.castConsumableOnMonster", cast(101)),
        json!({"itemId":101.0,"actionId":0.0,"monsterMapId":1.0})
    );
    assert_eq!(game.tick(), ["%xt%zm%gar%1%0%i1>m:1%101%wvz%"]);
    game.call("combat.cancelAutoAttack", json!([]));
    game.packet("sars", json!({"iRes":1,"cInf":"p:7","actID":0}));
    game.world
        .character
        .set_consumable(Some(ItemId(102)), now());
    game.packet("seia", json!({"iRes":1,"o":{"cd":60000,"tgt":"s"}}));
    assert_eq!(
        game.call("combat.getSkillCooldownRemaining", json!([5])),
        2020.0
    );
    advance(Duration::from_millis(2020)).await;
    assert_eq!(game.call("combat.useSkill", json!(["5"])), true);
    assert_eq!(game.tick(), ["%xt%zm%gar%1%1%i1>p:7%102%wvz%"]);
    advance(Duration::from_secs(3)).await;
    assert!(game.tick().is_empty());
    assert_eq!(game.call("combat.canUseSkill", json!([5])), true);
}

#[tokio::test(start_paused = true)]
async fn movement_uses_the_saved_speed_and_applies_the_requested_landing_only_on_arrival() {
    let mut game = Game::ready();
    game.combat.set_walk_speed(13);
    assert_eq!(game.call("player.walkTo", json!([1, 2, 2.5])), true);
    assert_eq!(game.call("player.walkTo", json!([2, 3, 0.5])), true);
    game.call("player.walkTo", json!([3, 4, 0]));
    game.call("skua.walkTo", json!([5, 6, 0]));
    game.call("skua.walkTo", json!([7, 8, 8]));
    game.call("player.walkTo", json!([9, 10, 8]));
    assert_eq!(game.world.me().unwrap().position, Some((9, 10)));
    game.call("player.joinMap", json!(["forest-123", "r4", "Left"]));
    assert_eq!(
        game.world.location(),
        Some(("battleunderb", "Enter", "Spawn"))
    );
    assert_eq!(
        game.tick(),
        [
            "%xt%zm%mv%42%1%2%2.5%",
            "%xt%zm%mv%42%2%3%0.5%",
            "%xt%zm%mv%42%3%4%13%",
            "%xt%zm%mv%42%5%6%0%",
            "%xt%zm%mv%42%7%8%13%",
            "%xt%zm%mv%42%9%10%8%",
            "%xt%zm%cmd%42%tfer%Hero%forest-123%r4%Left%"
        ]
    );
    game.packet(
        "moveToArea",
        json!({"areaId":43,"areaName":"forest-123","intType":1,"uoBranch":[
            {"entID":7,"strUsername":"Hero","strFrame":"Enter","strPad":"Spawn"}
        ]}),
    );
    assert_eq!(game.world.location(), Some(("forest", "r4", "Left")));
    assert_eq!(game.world.me().unwrap().position, None);
    assert!(game.tick().is_empty());

    game.call("player.joinMap", json!(["cave", "R4", "Left"]));
    game.packet(
        "moveToArea",
        json!({
            "areaId":44, "areaName":"cave-1", "intType":1, "objLock":{"r4":2}, "intKillCount":0,
            "uoBranch":[{"entID":7,"strFrame":"r1","strPad":"Right"}]
        }),
    );
    assert_eq!(game.world.location(), Some(("cave", "r1", "Right")));
}

#[tokio::test(start_paused = true)]
async fn an_aggressive_respawn_causes_one_immediate_wake_in_the_active_cell() {
    let mut game = Game::ready();
    game.jump();
    game.packet("mtls", json!({"id":1, "o":{"intHP":0,"intState":0}}));
    game.packet("respawnMon", json!(["respawnMon", -1, "1,1,2"]));
    let wake = now();
    advance(Duration::from_millis(50)).await;
    assert_eq!(game.combat.deadline(), Some(wake));
    assert_eq!(game.tick(), ["%xt%zm%aggroMon%42%1%"]);
    assert_eq!(game.combat.deadline(), None);
    assert!(game.tick().is_empty());
}

#[tokio::test(start_paused = true)]
async fn force_selects_a_living_target_and_a_missing_item_reply_releases_its_lock() {
    let mut game = Game::ready();
    assert_eq!(
        game.call("combat.useSkill", json!(["1", null, true])),
        false
    );
    game.jump();
    assert_eq!(
        game.call("combat.useSkill", json!(["1", null, false])),
        false
    );
    assert_eq!(game.call("combat.useSkill", json!(["1", null, true])), true);
    assert_eq!(game.world.target, Some(MonMapId(1)));
    assert_eq!(game.sent, ["%xt%zm%gar%1%0%a1>m:1,a1>m:2%wvz%"]);
    game.world
        .character
        .set_consumable(Some(ItemId(101)), now());
    advance(Duration::from_secs(4)).await;
    assert_eq!(game.call("combat.canUseSkill", json!([5])), false);
    advance(Duration::from_secs(1)).await;
    assert_eq!(game.call("combat.canUseSkill", json!([5])), true);
}
