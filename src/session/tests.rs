use super::*;
use crate::bridge::{
    Drained, GameAction, Lagged, MAILBOX_CAPACITY, bank, from_json, inventory, player, to_json,
    world,
};
use futures::FutureExt as _;
use ruffle_core::{PlayerBuilder, tag_utils::SwfMovie};
use std::{
    pin::pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Wake, Waker},
};
use swf::avm1::types::{Action, DefineFunction, Push, Value as Avm1};
fn text(value: &str) -> &swf::SwfStr {
    swf::SwfStr::from_utf8_str(value)
}

fn push(values: Vec<Avm1<'_>>) -> Action<'_> {
    Action::Push(Push { values })
}

fn external_interface() -> [Action<'static>; 6] {
    [
        push(vec![Avm1::Str(text("flash"))]),
        Action::GetVariable,
        push(vec![Avm1::Str(text("external"))]),
        Action::GetMember,
        push(vec![Avm1::Str(text("ExternalInterface"))]),
        Action::GetMember,
    ]
}

fn bytes(actions: &[Action<'_>]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut writer = swf::avm1::write::Writer::new(&mut output, 10);
    for action in actions {
        writer.write_action(action).unwrap();
    }
    output
}

fn calling<'a>(method: &'a str, mut args: Vec<Action<'a>>, count: i32) -> Vec<Action<'a>> {
    args.push(push(vec![Avm1::Int(count)]));
    args.extend(external_interface());
    args.extend([
        push(vec![Avm1::Str(text(method))]),
        Action::CallMethod,
        Action::Pop,
    ]);
    args
}

fn fixture_swf() -> Vec<u8> {
    let echo = bytes(&[
        push(vec![Avm1::Str(text("x"))]),
        Action::GetVariable,
        Action::Return,
    ]);
    let throw = bytes(&[push(vec![Avm1::Str(text("boom"))]), Action::Throw]);
    let raising = |event: &'static str, param: &'static str| {
        let mut raise = calling(
            "call",
            vec![
                push(vec![Avm1::Str(text(param))]),
                Action::GetVariable,
                push(vec![Avm1::Str(text(event))]),
            ],
            2,
        );
        raise.extend([push(vec![Avm1::Bool(true)]), Action::Return]);
        bytes(&raise)
    };
    let raise = raising("onConnection", "status");
    let send = raising("onSmartFoxDebug", "line");
    let mut main = Vec::new();
    for (name, params, body) in [
        ("probe.echo", vec![text("x")], echo.as_slice()),
        ("probe.throw", vec![], throw.as_slice()),
        ("probe.raise", vec![text("status")], raise.as_slice()),
        ("probe.send", vec![text("line")], send.as_slice()),
    ] {
        main.push(Action::DefineFunction(DefineFunction {
            name: text(""),
            params,
            actions: body,
        }));
        main.extend(calling(
            "addCallback",
            vec![push(vec![Avm1::Null, Avm1::Str(text(name))])],
            3,
        ));
    }
    main.extend(calling(
        "call",
        vec![push(vec![Avm1::Str(text("onLoaded"))])],
        1,
    ));
    main.push(Action::Stop);
    let main = bytes(&main);
    let header = swf::Header {
        compression: swf::Compression::None,
        version: 10,
        stage_size: swf::Rectangle {
            x_min: swf::Twips::ZERO,
            x_max: swf::Twips::from_pixels(100.0),
            y_min: swf::Twips::ZERO,
            y_max: swf::Twips::from_pixels(100.0),
        },
        frame_rate: swf::Fixed8::from_f32(24.0),
        num_frames: 1,
    };
    let mut output = Vec::new();
    swf::write_swf(
        &header,
        &[swf::Tag::DoAction(&main), swf::Tag::ShowFrame],
        &mut output,
    )
    .unwrap();
    output
}

pub(crate) fn fixture() -> (Arc<Mutex<Player>>, Session) {
    let (player, bridge) = unloaded_fixture(&fixture_swf());
    player.lock().unwrap().run_frame();
    (player, bridge)
}

pub(crate) fn unloaded_fixture(bytes: &[u8]) -> (Arc<Mutex<Player>>, Session) {
    let movie = SwfMovie::from_data(bytes, "file:///mira/fixture.swf".into(), None, None).unwrap();
    let bridge = Session::default();
    let player = PlayerBuilder::new()
        .with_movie(movie)
        .with_external_interface(Box::new(bridge.clone()))
        .build();
    bridge.attach(&player);
    (player, bridge)
}

pub(crate) fn connection(status: &str) -> Event {
    Event::Connection {
        status: status.into(),
    }
}

pub(crate) fn as3_fixture(source: &str, output: &str) -> (Arc<Mutex<Player>>, Session) {
    let sdk = std::env::var_os("AS3_SDK")
        .or_else(|| std::env::var_os("FLEX_HOME"))
        .unwrap();
    let status = std::process::Command::new(std::path::Path::new(&sdk).join("bin/mxmlc"))
        .args([
            &format!("-source-path={source},as3/src"),
            "-target-player=32.0",
            "-static-link-runtime-shared-libraries=true",
            "-default-frame-rate=1",
            &format!("-output={output}"),
            &format!("{source}/mira/Main.as"),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let (player, bridge) = unloaded_fixture(&std::fs::read(output).unwrap());
    player.lock().unwrap().run_frame();
    (player, bridge)
}

#[test]
#[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
fn rest_only_reaches_the_game_while_idle() {
    let (_player, bridge) = as3_fixture("as3/tests/reads", "target/rest.swf");
    for (state, idle) in [(2.0, false), (0.0, false), (1.0, true)] {
        bridge
            .call("setRestState", vec![Value::Number(state)])
            .unwrap();
        assert_eq!(player::rest(&bridge).unwrap(), idle);
        let rests = bridge.call("restCount", vec![]).unwrap();
        assert_eq!(rests, Value::Number(if idle { 1.0 } else { 0.0 }));
    }
}

#[test]
#[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
fn action_cooldown_survives_a_disconnect() {
    use serde_json::json;

    let (_player, bridge) = as3_fixture("as3/tests/reads", "target/cooldown.swf");
    let available = || world::is_action_available(&bridge, GameAction::EquipItem);
    let set_world = |world| bridge.call("setWorld", vec![from_json(world)]).unwrap();

    set_world(json!({"lock": {"equipItem": {"ts": 0, "cd": f64::MAX}}}));
    assert_eq!(available(), Ok(false));
    set_world(json!(null));
    assert_eq!(available(), Ok(false));
    set_world(json!({"lock": {"equipItem": {"ts": 0, "cd": 1500}}}));
    assert_eq!(available(), Ok(true));
}

#[test]
#[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
#[expect(
    clippy::disallowed_methods,
    reason = "checks both candidate lists before Rust filters them"
)]
fn boost_reads_only_transfer_server_use_candidates_from_each_list() {
    use serde_json::json;

    let (_player, bridge) = as3_fixture("as3/tests/reads", "target/boosts.swf");
    let carried = json!([
        {"ItemID": 1, "sName": "Cape", "sType": "Cape", "sLink": "xpboost"},
        {"ItemID": 2, "sName": "XP", "sType": "sErVeRuSe", "sLink": "XPBoost::20", "iQty": 3}
    ]);
    let banked = json!([
        {"ItemID": 3, "sName": "Potion", "sType": "ServerUse", "sLink": "tonic", "iQty": 4},
        {"ItemID": 4, "sName": "Hat"}
    ]);
    let world = json!({"myAvatar": {"items": carried}, "bankinfo": {"BankArray": banked}});
    bridge.call("setWorld", vec![from_json(world)]).unwrap();
    assert_eq!(
        to_json(inventory::get_boost_candidates(&bridge).unwrap()),
        json!([{"itemId": 2.0, "name": "XP", "category": "sErVeRuSe", "link": "XPBoost::20", "quantity": 3.0}])
    );
    assert_eq!(
        to_json(bank::get_boost_candidates(&bridge).unwrap()),
        json!([{"itemId": 3.0, "name": "Potion", "category": "ServerUse", "link": "tonic", "quantity": 4.0}])
    );
}

#[test]
#[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
fn animation_limiter_suppresses_combat_between_enter_frame_and_render() {
    let (player, bridge) = as3_fixture("as3/tests", "target/animation-limiter.swf");

    let attack = |command: &'static str| {
        bridge.call("attack", vec![command.into()]).unwrap();
        player.lock().unwrap().render();
        to_json(bridge.call("effects", vec![]).unwrap())
    };
    player.lock().unwrap().run_frame();
    assert_eq!(attack("ct"), serde_json::json!(["Idle", false, false]));
    assert_eq!(attack("cb"), serde_json::json!(["Idle", false, false]));
    bridge.call("present", vec![Value::Bool(false)]).unwrap();
    for _ in 0..10 {
        for _ in 0..4 {
            bridge.call("attack", vec!["ct".into()]).unwrap();
        }
        let mut hidden = player.lock().unwrap();
        hidden.run_frame();
        assert!(!hidden.mutate_with_update_context(|context| context.stage.invalidated()));
    }
    assert_eq!(bridge.call("pendingSpells", vec![]), Ok(Value::Number(0.0)));
    assert_eq!(
        to_json(bridge.call("effects", vec![]).unwrap()),
        serde_json::json!(["Idle", false, false])
    );
    assert_eq!(attack("ct"), serde_json::json!(["Attack", true, true]));
    bridge.call("present", vec![Value::Bool(true)]).unwrap();
    assert_eq!(
        to_json(bridge.call("effects", vec![]).unwrap()),
        serde_json::json!(["Idle", false, false])
    );
    assert_eq!(attack("ct"), serde_json::json!(["Idle", false, false]));
    bridge.call("resume", vec![]).unwrap();
    assert_eq!(attack("ct"), serde_json::json!(["Attack", true, true]));
}

#[test]
fn calls_reach_loader_callbacks_and_report_their_failures() {
    let (_player, bridge) = fixture();
    assert!(bridge.loaded());
    assert_eq!(
        bridge.call("probe.echo", vec!["hello".into()]),
        Ok("hello".into())
    );
    assert_eq!(
        bridge.call("probe.throw", vec![]),
        Err(BridgeError::Threw {
            callback: "probe.throw",
            message: "boom".into()
        })
    );
    assert_eq!(
        bridge.call("probe.missing", vec![]),
        Err(BridgeError::Unavailable("probe.missing"))
    );
}

#[test]
fn waiting_for_the_loader_ends_once_its_callbacks_are_registered() {
    let (player, bridge) = unloaded_fixture(&fixture_swf());
    let mut waiting = pin!(bridge.ready());
    let mut context = Context::from_waker(Waker::noop());
    assert_eq!(
        bridge.call("probe.echo", vec!["hello".into()]),
        Err(BridgeError::Unavailable("probe.echo"))
    );
    assert!(waiting.as_mut().poll(&mut context).is_pending());

    player.lock().unwrap().run_frame();
    assert!(waiting.poll(&mut context).is_ready());
    assert_eq!(
        bridge.call("probe.echo", vec!["hello".into()]),
        Ok("hello".into())
    );
    assert_eq!(bridge.ready().now_or_never(), Some(()));
}

#[test]
fn a_call_after_the_player_is_gone_reports_that_it_stopped() {
    let (player, bridge) = fixture();
    drop(player);
    assert_eq!(
        bridge.call("probe.echo", vec!["hello".into()]),
        Err(BridgeError::Stopped)
    );
}

#[test]
fn events_raised_during_a_call_reach_matching_subscribers_in_order() {
    let (_player, bridge) = fixture();
    let connections = bridge.subscribe(|event| matches!(event, Event::Connection { .. }));
    let debug = bridge.subscribe(|event| matches!(event, Event::Debug { .. }));
    bridge
        .call("probe.raise", vec!["OnConnection".into()])
        .unwrap();
    bridge
        .call("probe.raise", vec!["OnConnectionLost".into()])
        .unwrap();
    assert_eq!(
        connections.next().now_or_never(),
        Some(Ok(connection("OnConnection")))
    );
    assert_eq!(
        connections.next().now_or_never(),
        Some(Ok(connection("OnConnectionLost")))
    );
    assert_eq!(connections.next().now_or_never(), None);
    assert_eq!(debug.next().now_or_never(), None);
}

#[test]
fn a_subscriber_that_falls_behind_is_told_once_and_then_resumes() {
    let (_player, bridge) = fixture();
    let events = bridge.subscribe(|_| true);
    for _ in 0..=MAILBOX_CAPACITY {
        bridge.call("probe.raise", vec!["old".into()]).unwrap();
    }
    assert_eq!(events.next().now_or_never(), Some(Err(Lagged)));
    assert_eq!(events.next().now_or_never(), None);
    bridge.call("probe.raise", vec!["new".into()]).unwrap();
    assert_eq!(events.next().now_or_never(), Some(Ok(connection("new"))));
}

#[test]
fn draining_takes_everything_buffered_and_reports_a_fall_behind_once() {
    let (_player, bridge) = fixture();
    let events = bridge.subscribe(|_| true);
    assert_eq!(events.drain().now_or_never(), None);
    for status in ["first", "second"] {
        bridge.call("probe.raise", vec![status.into()]).unwrap();
    }
    assert_eq!(
        events.drain().now_or_never(),
        Some(Drained {
            events: vec![connection("first"), connection("second")],
            lagged: false
        })
    );
    for _ in 0..=MAILBOX_CAPACITY {
        bridge.call("probe.raise", vec!["old".into()]).unwrap();
    }
    bridge.call("probe.raise", vec!["new".into()]).unwrap();
    assert_eq!(
        events.drain().now_or_never(),
        Some(Drained {
            events: vec![connection("new")],
            lagged: true
        })
    );
    assert_eq!(events.drain().now_or_never(), None);
}

#[test]
fn a_waiting_subscriber_is_woken_when_its_event_arrives() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let (_player, bridge) = fixture();
    let events = bridge.subscribe(|event| matches!(event, Event::Connection { .. }));
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut next = pin!(events.next());
    assert!(
        next.as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    bridge
        .call("probe.raise", vec!["OnConnectionLost".into()])
        .unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        next.poll(&mut Context::from_waker(&waker)),
        Poll::Ready(Ok(connection("OnConnectionLost")))
    );
}

#[tokio::test]
async fn lite_answers_supported_calls_during_login_and_disconnect() {
    use serde_json::json;
    let network = crate::net::PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
    let session = Session::lite(network.open(tokio::runtime::Handle::current()).unwrap());
    let check = || {
        for (callback, args, expected) in [
            ("player.getHp", json!([]), json!(0.0)),
            ("player.getGold", json!([]), json!(0.0)),
            ("player.getAvatarState", json!([]), json!(null)),
            ("player.getCell", json!([]), json!(null)),
            ("player.getMap", json!([]), json!(null)),
            ("player.isAfk", json!([]), json!(false)),
            ("player.getAuras", json!([]), json!([])),
            ("player.getData", json!([]), json!(null)),
            ("players.getAll", json!([]), json!([])),
            ("world.getLocation", json!([]), json!(null)),
            ("world.getMonsters", json!([]), json!([])),
            ("world.getCells", json!([]), json!([])),
            ("combat.getTarget", json!([]), json!(null)),
            ("inventory.getItem", json!([{"itemId":1}]), json!(null)),
            ("items.locate", json!([{"name":"Gem"}]), json!(null)),
            ("drops.getItems", json!([]), json!([])),
            ("bank.getItems", json!([]), json!([])),
            ("skua.freeSlots", json!(["bank"]), json!(0.0)),
            ("skua.cellPlayers", json!([]), json!("[]")),
            ("skua.getMonsters", json!([]), json!("[]")),
            (
                "flash.getGameObject",
                json!(["world.strFrame"]),
                json!("null"),
            ),
            ("flash.getGameObjectS", json!(["serverIP"]), json!(null)),
            ("player.joinMap", json!(["cave", null, null]), json!(null)),
            ("player.jump", json!(["Enter", "Spawn"]), json!(null)),
        ] {
            let Value::List(args) = from_json(args) else {
                unreachable!()
            };
            assert_eq!(
                session.call(callback, args).map(to_json),
                Ok(expected),
                "{callback}"
            );
        }
        assert!(matches!(
            session.call(
                "flash.getGameObject",
                vec![Value::String("world.unknown".into())]
            ),
            Err(BridgeError::Unsupported(_))
        ));
    };
    check();
    session.publish_for_test(crate::bridge::testing::packet(json!([
        "loginResponse",
        "-1",
        "1",
        "7",
        "Hero"
    ])));
    session.publish_for_test(crate::bridge::testing::packet(
        json!({"cmd":"loadInventoryBig","items":[{"ItemID":1,"iQty":1}]}),
    ));
    session.publish_for_test(Event::Connection {
        status: "OnConnectionLost".to_owned(),
    });
    check();
}
