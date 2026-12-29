use mira_protocol::world::Target;
use mira_protocol::{
    AreaId, Clock, EntityId, Framer, ItemId, ManualClock, Message, MonMapId, QuestId, World,
    WorldEvent, parse, unpack,
};

fn replay(world: &mut World, fixture: &str, mut check: impl FnMut(&World, &str, &[WorldEvent])) {
    let clock = ManualClock::new(1_000);
    let mut framer = Framer::default();
    let mut decoded = 0;
    for (line, record) in fixture.lines().enumerate() {
        let (direction, packet) = record.split_once(' ').unwrap();
        framer
            .push(format!("{packet}\0").as_bytes(), |frame| {
                decoded += 1;
                let text = unpack(frame).unwrap();
                let message = parse(&text).unwrap_or_else(|e| panic!("line {}: {e}", line + 1));
                if direction == ">" {
                    if let Message::Xt(xt) = &message {
                        world.record_outgoing(
                            xt.cmd,
                            &xt.args().collect::<Vec<_>>(),
                            clock.now_ms(),
                        );
                    }
                } else {
                    assert_eq!(direction, "<");
                    let cmd = match &message {
                        Message::Xt(xt) => xt.cmd,
                        Message::Json { cmd, .. } => cmd,
                        Message::Xml(xml) => &xml.action,
                    };
                    let events = world.apply(&message, clock.now_ms());
                    for event in &events {
                        if let WorldEvent::Malformed(field) = event {
                            panic!("{cmd} line {}: malformed {field}", line + 1);
                        }
                    }
                    check(world, cmd, &events);
                }
            })
            .unwrap();
        clock.advance(10);
    }
    assert_eq!(decoded, fixture.lines().count());
}

fn logged_in() -> World {
    let mut world = World::new();
    replay(
        &mut world,
        include_str!("fixtures/login.wire"),
        |_, _, _| {},
    );
    world
}

#[test]
fn login_builds_the_room_character_and_inventory() {
    let w = logged_in();
    assert_eq!(w.uid, Some(EntityId(101)));
    assert_eq!(w.char_id, Some(201));
    assert_eq!(w.username, "aster");
    assert_eq!(w.server_time, "2000-01-01T12:00:00");
    assert_eq!(w.room.id, Some(AreaId(2)));
    assert_eq!(w.room.name, "battleon-1");
    assert_eq!(w.room.map_name, "battleon");
    assert_eq!(w.room.players.len(), 5);
    assert_eq!(w.room.players["cove"].class, "Legion Revenant");
    let me = w.me().unwrap();
    assert_eq!(me.vitals.hp, Some(1062));
    assert_eq!(me.class, "Healer");
    assert_eq!(me.auras.passives.len(), 2);
    assert_eq!(w.skills.active.len(), 6);
    assert_eq!(w.skills.haste(), 0.0913);
    assert_eq!(w.inventory.items.len(), 6);
    assert_eq!(
        (
            w.inventory.bag_slots,
            w.inventory.house_slots,
            w.inventory.bank_slots
        ),
        (120, 95, 120)
    );
    assert_eq!(w.gold, 10_000);
}

#[test]
fn bank_round_trip_does_not_charge_a_slot_for_an_ac_item() {
    let mut w = logged_in();
    let mut moves = vec![];
    replay(&mut w, include_str!("fixtures/bank.wire"), |w, _, _| {
        let item = ItemId(45739);
        moves.push((
            w.inventory.bank.iter().any(|i| i.id == item),
            w.inventory.item(item).is_some(),
        ));
        assert_eq!(w.inventory.bank_count, 0);
    });
    assert_eq!(moves, [(true, false), (false, true)]);
}

#[test]
fn quest_consumes_each_temporary_grant_and_advances_once() {
    let mut w = World::new();
    let quest = QuestId(8543);
    let mut grants = 0;
    let mut completions = 0;
    replay(
        &mut w,
        include_str!("fixtures/quest.wire"),
        |w, cmd, _| match cmd {
            "addItems" => {
                assert!(w.accepted_quests.contains(&quest));
                assert_eq!(w.inventory.temp[0].id, ItemId(68415));
                assert_eq!(w.inventory.temp[0].qty, 1);
                grants += 1;
            }
            "ccqr" => {
                assert!(w.inventory.temp.is_empty());
                assert!(!w.accepted_quests.contains(&quest));
                completions += 1;
            }
            _ => {}
        },
    );
    assert_eq!((grants, completions), (3, 3));
    assert_eq!(w.progress.value(448), Some(1));
    assert_eq!(w.quests[&quest].turn_in[0].name, "100 Yards Kicked");
    assert!(w.inventory.item(ItemId(68415)).is_none());
}

#[test]
fn combat_counts_deaths_once_and_preserves_authoritative_respawns() {
    let mut w = logged_in();
    let mut kills = vec![];
    let mut refusals = 0;
    let mut respawns = 0;
    let mut batches = 0;
    let mut heals = 0;
    replay(
        &mut w,
        include_str!("fixtures/combat.wire"),
        |w, cmd, events| {
            batches += usize::from(cmd == "ct");
            if cmd == "respawnMon" {
                let id = [1, 2, 3, 4, 5, 1, 3, 2][respawns];
                let vitals = w.room.monsters[&MonMapId(id)].vitals;
                assert_eq!(vitals.hp, Some(if id == 5 { 3600 } else { 2660 }));
                assert_eq!(vitals.state, Some(1));
                respawns += 1;
            }
            for event in events {
                match event {
                    WorldEvent::MonsterKilled(id) => kills.push(id.0),
                    WorldEvent::SkillResult {
                        caster: Target::Player(EntityId(101)),
                        act_id: -1,
                        result: 0,
                    } => refusals += 1,
                    WorldEvent::Action(result) if result.hp.is_some_and(|n| n < 0) => heals += 1,
                    _ => {}
                }
            }
        },
    );
    assert_eq!(batches, 24);
    assert_eq!(kills, [1, 2, 3, 4, 5, 1, 2, 3]);
    assert_eq!((w.room.kills, respawns, refusals), (8, 8, 1));
    assert!(heals > 0);
    assert_eq!(w.gold, 11_579);
    assert_eq!(w.me().unwrap().auras.active(2000).count(), 0);
}

#[test]
fn four_enhancements_apply_and_charge_individually() {
    let mut w = logged_in();
    for item in &mut w.inventory.items {
        item.enhancement = None;
    }
    replay(&mut w, include_str!("fixtures/enhance.wire"), |_, _, _| {});
    for (id, level) in [(15651, 14), (20664, 16), (20665, 13), (20666, 15)] {
        let enh = w.inventory.item(ItemId(id)).unwrap().enhancement.unwrap();
        assert_eq!((enh.pattern, enh.level), (9, level));
    }
    assert_eq!(w.gold, 7260);
}

#[test]
fn unclaimed_offers_stay_separate_and_achievement_bits_set_then_clear() {
    let mut w = World::new();
    let mut masks = vec![];
    replay(&mut w, include_str!("fixtures/drops.wire"), |w, cmd, _| {
        if cmd == "setAchievement" {
            masks.push(w.progress.achievements["ia1"]);
        }
        for id in [11285, 6697] {
            assert!(w.inventory.item(ItemId(id)).is_none());
        }
    });
    assert_eq!(
        masks,
        [256, 384, 8576, 9088, 10112, 9856, 9728, 1536, 1024, 0]
    );
    assert_eq!(
        w.inventory
            .drops
            .iter()
            .map(|i| (i.id.0, i.qty))
            .collect::<Vec<_>>(),
        [(11285, 3), (6697, 5)]
    );
    assert_eq!(w.inventory.item(ItemId(598)).unwrap().qty, 1171);
    assert_eq!(w.inventory.factions.len(), 2);
    assert_eq!(w.inventory.procs[&15], "Ravenous");
}

#[test]
fn merge_picks_up_consumes_and_buys_against_the_server_balance() {
    let mut w = World::new();
    replay(
        &mut w,
        include_str!("fixtures/merge.wire"),
        |w, cmd, _| match cmd {
            "getDrop" => assert_eq!(
                w.inventory.item(ItemId(29749)).unwrap().name,
                "Synderes' Souvenir"
            ),
            "balance" => assert_eq!(w.gold, 5000),
            "turnIn" => assert!(w.inventory.item(ItemId(29749)).is_none()),
            _ => {}
        },
    );
    assert!(w.inventory.item(ItemId(29749)).is_none());
    assert_eq!(
        w.inventory.item(ItemId(29576)).unwrap().name,
        "NO BOTS Armor"
    );
    assert_eq!(w.gold, 4000);
    assert_eq!(w.room.players["halo"].cell, "Enter");
}
