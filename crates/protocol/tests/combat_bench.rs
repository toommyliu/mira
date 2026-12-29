use std::{hint::black_box, time::Instant};

use mira_protocol::{MonMapId, World, WorldEvent, parse, unpack};

const FIGHT: &str = r#"{"t":"xt","b":{"o":{"cmd":"ct","p":{"player1":{"intState":2,"intHP":4850,"intMP":76},"player2":{"intState":2,"intHP":5910,"intMP":89}},"m":{"2":{"intState":2,"intHP":7775},"3":{"intState":2,"intHP":9130}},"anims":[{"cInf":"p:1","tInf":"m:2","animStr":"Attack1"},{"cInf":"m:2","tInf":"p:1"}],"a":[{"cmd":"aura+","tInf":"p:1","auras":[{"nam":"Focus","dur":5,"stk":1}]}],"sara":[{"actionResult":{"cInf":"p:1","tInf":"m:2","ct":0}}]}}}"#;
const COUNTER: &str = r#"{"t":"xt","b":{"o":{"cmd":"ct","m":{"2":{"intState":2,"intHP":8000}},"anims":[{"msg":"<mon> prepares a counter attack!","cInf":"m:2","tInf":"p:1"}],"a":[{"cmd":"aura++","tInf":"m:2","auras":[{"nam":"Counter Attack","dur":5,"stk":1}]}],"sara":[{"actionResult":{"cInf":"m:2","ct":4500}}]}}}"#;
const FADE: &str = r#"{"t":"xt","b":{"o":{"cmd":"ct","m":{"2":{"intState":0,"intHP":0}},"a":[{"cmd":"aura--","tInf":"m:2","aura":{"nam":"Counter Attack"}},{"cmd":"aura-","tInf":"p:1","aura":{"nam":"Sun's Heat"}}]}}}"#;
const STREAM: [&str; 10] = [
    FIGHT, FIGHT, FIGHT, COUNTER, FIGHT, FIGHT, FIGHT, FIGHT, FIGHT, FADE,
];

#[test]
#[ignore]
fn combat_decode_and_apply() {
    let packets = std::env::var("MIRA_BENCH_PACKETS")
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or(100);
    assert!(packets > 0 && packets.is_multiple_of(STREAM.len()));
    for reuse in [false, true] {
        let mut world = World::new();
        world.apply(
            &parse("%xt%loginResponse%-1%true%1%player1%Welcome!%").unwrap(),
            0,
        );
        let mut events = Vec::new();
        let mut outputs = 0;
        let mut kills = 0;
        let start = Instant::now();
        for (i, packet) in STREAM.into_iter().cycle().take(packets).enumerate() {
            let text = unpack(black_box(packet.as_bytes())).unwrap();
            let message = parse(&text).unwrap();
            if reuse {
                events.clear();
                world.apply_into(&message, i as i64, &mut events);
            } else {
                events = world.apply(&message, i as i64);
            }
            for event in black_box(&events) {
                match event {
                    WorldEvent::MonsterKilled(MonMapId(2)) => kills += 1,
                    WorldEvent::Malformed(section) => panic!("malformed {section}"),
                    _ => {}
                }
            }
            outputs += events.len();
        }
        let elapsed = start.elapsed();
        assert_eq!(outputs, packets / STREAM.len() * 28);
        assert_eq!(kills, packets / STREAM.len());
        assert_eq!(world.room.monsters[&MonMapId(2)].vitals.hp, Some(0));
        let me = world.me().unwrap();
        assert_eq!(me.vitals.mp, Some(76));
        assert_eq!(
            me.auras
                .active(packets as i64)
                .next()
                .unwrap()
                .name
                .as_str(),
            "Focus"
        );
        let mode = if reuse { "apply_into" } else { "apply" };
        eprintln!(
            "combat decode + {mode} ({packets} packets, {outputs} events, {kills} kills): {:.1} ns/packet",
            elapsed.as_nanos() as f64 / packets as f64
        );
    }
}
