use super::*;
use crate::{
    bridge::{Event, Events, packets::Sender},
    domain::testing::FakeLoader,
    scripting::{
        self,
        feeds::{FeedId, Request as F},
        packets::Request as PK,
    },
};

#[test]
fn waiting_for_a_packet_subscribes_before_the_trigger_and_returns_the_first_match() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Packets, Wait } from "mira";

export default function* () {
  const reply = yield* Wait.forPacket(
    { from: "server", cmd: "loadShop" },
    { trigger: () => Packets.sendToServer("%xt%zm%loadShop%1%5%"), timeout: "5 seconds" },
  );
  console.log(JSON.stringify(reply));
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                server(json!({ "type": "json", "dataObj": { "cmd": "loadShop", "shopId": 5 } })),
                server(json!({ "type": "json", "dataObj": { "cmd": "loadShop", "shopId": 6 } })),
            ])),
            Request::Packets(PK::SendToServer { .. }) => Some(Ok(json!(true))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"{"from":"server","format":"json","cmd":"loadShop","data":{"cmd":"loadShop","shopId":5}}"#
        ]
    );
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Packets(PK::Subscribe {
                    id: FeedId(1),
                    from: Some(Sender::Server),
                    cmds: Some(vec!["loadShop".into()]),
                })
            ),
            Seen::Call(
                2,
                Request::Packets(PK::SendToServer {
                    packet: "%xt%zm%loadShop%1%5%".into()
                })
            ),
            Seen::Call(3, Request::Feeds(F::Next { id: FeedId(1) })),
            Seen::Call(4, Request::Feeds(F::Close { id: FeedId(1) })),
            Seen::Ended,
        ]
    );
}

#[test]
fn a_packet_wait_ends_empty_when_the_connection_drops_the_time_runs_out_or_the_trigger_fails() {
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Wait } from "mira";

export default function* () {
  const client = yield* Wait.forPacket({ from: "client", cmd: "afk" });
  const str = yield* Wait.forPacket({ from: "server", cmd: "respawnMon" });
  const dropped = yield* Wait.forPacket({ cmd: "ct" });
  const late = yield* Wait.forPacket({ cmd: "ct" }, { timeout: "30 millis" });
  const skipped = yield* Wait.forPacket({ cmd: "ct" }, { trigger: () => Effect.succeed(false) });
  console.log(JSON.stringify([client, str, dropped, late, skipped]));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { id: FeedId(1) }) => batch(json!([
                { "from": "client", "packet": "[Sending - STR]: %xt%zm%afk%1%true%, (len: 24)" },
            ])),
            Request::Feeds(F::Next { id: FeedId(2) }) => batch(json!([server(
                json!({ "type": "str", "dataObj": ["respawnMon", "-1", "2,3"] })
            ),])),
            Request::Feeds(F::Next { id: FeedId(3) }) => batch(json!([{ "lost": true }])),
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"[{"from":"client","cmd":"afk","args":["true"]},{"from":"server","format":"str","cmd":"respawnMon","args":["2,3"]},null,null,null]"#
        ]
    );
}

#[test]
fn a_failing_packet_handler_fails_the_script() {
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Packets } from "mira";

export default function* () {
  yield* Packets.on({ from: "server", cmd: "ct" }, function* (packet) {
    console.log(packet.cmd);
    if (packet.format === "json" && packet.data["boom"]) {
      yield* Effect.fail(new Error("handler boom"));
    }
  });
  yield* Effect.never;
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => Some(Ok(json!({ "lagged": true, "items": [
                server(json!({ "type": "json", "dataObj": { "cmd": "ct" } })),
                server(json!({ "type": "json", "dataObj": { "cmd": "ct", "boom": true } })),
            ] }))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(failure(&finished.outcome).0, "handler boom");
    assert_eq!(
        finished.logs,
        [
            "warn: A subscription fell behind and dropped what it was holding.",
            "ct",
            "ct"
        ]
    );
}

#[test]
fn a_subscription_keeps_packets_that_arrive_after_a_wait_on_it_gives_up() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Packets } from "mira";

export default function* () {
  const cmd = ["ct", "respawnMon"];
  const subscribe = Packets.subscribe({ cmd });
  cmd.push("afk");
  const subscription = yield* subscribe;
  cmd.shift();
  console.log((yield* Effect.timeoutOption(subscription.take(), "30 millis"))._tag);
  console.log((yield* subscription.take()).cmd);
}
"#,
    )]);
    let player = FakePlayer::default();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the first wait gave up");
        std::thread::sleep(Duration::from_millis(5));
    }
    for held in player.held.lock().unwrap().drain(..) {
        held.reply.send(
            batch(json!([
                server(json!({ "type": "json", "dataObj": { "cmd": "ct" } })),
                server(json!({ "type": "str", "dataObj": ["respawnMon", "-1", "4"] })),
            ]))
            .unwrap(),
        );
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["None", "ct"]);
    let seen = player.seen();
    assert!(
        matches!(
            seen.first(),
            Some(Seen::Call(_, Request::Packets(PK::Subscribe { cmds: Some(cmds), .. })))
                if cmds == &["ct", "respawnMon"]
        ),
        "{seen:?}"
    );
    let nexts = seen
        .into_iter()
        .filter(|seen| matches!(seen, Seen::Call(_, Request::Feeds(F::Next { .. }))))
        .count();
    assert_eq!(nexts, 1);
}

#[test]
fn interrupting_a_take_as_it_starts_does_not_strand_the_next_take() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let pulls = Arc::new(AtomicUsize::new(0));
    let count = pulls.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber, Scheduler } from "effect";
import { Events } from "mira";

export default function* () {
  const messages = yield* Events.subscribe({ type: "message" });
  for (let budget = 4; budget <= 32; budget++) {
    const take = messages.take().pipe(Effect.provideService(Scheduler.MaxOpsBeforeYield, budget));
    const first = yield* Effect.forkChild(take, { startImmediately: true });
    yield* Fiber.interrupt(first);
    console.log((yield* Effect.timeout(messages.take(), "5 seconds")).text);
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": count.fetch_add(1, Ordering::Relaxed).to_string(), "monMapId": null }
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(pulls.load(Ordering::Relaxed), 29);
    assert_eq!(
        finished.logs,
        (0..29).map(|i| i.to_string()).collect::<Vec<_>>()
    );
}

#[test]
fn closing_a_subscription_fails_its_takes_and_ends_the_feed_before_the_script_does() {
    use scripting::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber } from "effect";
import { Packets, Session } from "mira";

export default function* () {
  for (const subscription of [yield* Packets.subscribe(), yield* Session.subscribe("Leader")]) {
    const pending = yield* Effect.forkChild(subscription.take(), { startImmediately: true });
    const closing = yield* Effect.forkChild(subscription.close());
    for (const [label, take] of [
      ["queued", subscription.take()],
      ["waiting", Fiber.join(pending)],
      ["later", subscription.take()],
    ]) {
      try {
        yield* take;
      } catch (error) {
        console.log(`${label}: ${error}`);
      }
    }
    yield* Fiber.join(closing);
    yield* subscription.close();
  }
  yield* Packets.sendToServer("%xt%zm%afk%1%false%");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) | Request::Session(SE::Watch { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "queued: Error: the subscription is closed",
            "waiting: Error: the subscription is closed",
            "later: Error: the subscription is closed",
            "queued: Error: the subscription is closed",
            "waiting: Error: the subscription is closed",
            "later: Error: the subscription is closed",
        ]
    );
    let calls: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Feeds(F::Close { .. })) => Some("close"),
            Seen::Call(_, Request::Session(SE::Watch { .. })) => Some("watch"),
            Seen::Call(_, Request::Packets(PK::SendToServer { .. })) => Some("send"),
            _ => None,
        })
        .collect();
    assert_eq!(calls, ["close", "watch", "send"]);
}

#[tokio::test]
async fn waiting_for_a_filtered_event_keeps_the_native_wait_pending_until_a_match() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Packets, Wait } from "mira";

export default function* () {
  const death = yield* Wait.forEvent(
    { type: "monsterDeath", monMapId: 4 },
    { trigger: () => Packets.sendToServer("%xt%zm%aggroMon%1%4%") },
  );
  console.log(JSON.stringify(death));
}
"#,
    )]);
    let (send, calls) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            if let ToPlayer::Call(call) = message {
                let _ = send.send(call);
            }
        }),
    );
    let receive = || calls.recv_timeout(Duration::from_secs(5)).unwrap();
    let events = Events::default();
    let tab = scripting::feeds::Tab::default();
    let feeds = tab.feeds();
    let loader = std::rc::Rc::new(FakeLoader::new(|callback, _| {
        panic!("{callback} was called")
    }));

    let subscribe = receive();
    let Request::Events(request) = subscribe.request else {
        panic!(
            "expected an event subscription, got {:?}",
            subscribe.request
        );
    };
    subscribe.reply.send(scripting::events::serve(
        &loader,
        |wants| events.subscribe_unbounded(wants),
        &Default::default(),
        &feeds,
        request,
    ));
    tab.turn();
    let trigger = receive();
    assert_eq!(
        trigger.request,
        Request::Packets(PK::SendToServer {
            packet: "%xt%zm%aggroMon%1%4%".into(),
        })
    );
    trigger.reply.send(Ok(json!(true)));

    let call = receive();
    let Request::Feeds(request @ F::Next { .. }) = call.request else {
        panic!("expected a feed wait, got {:?}", call.request);
    };
    let mut next = std::pin::pin!(scripting::feeds::serve(&feeds, request));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let fight = |monsters| {
        events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": { "cmd": "ct", "m": monsters } })
                .to_string()
                .into(),
        });
        tab.turn();
    };
    assert!(next.as_mut().poll(&mut cx).is_pending());
    fight(json!({ "4": { "intState": 2, "intHP": 50 } }));
    assert!(next.as_mut().poll(&mut cx).is_pending(), "no monster died");
    fight(json!({ "3": { "intState": 0 } }));
    assert!(
        next.as_mut().poll(&mut cx).is_pending(),
        "a different monster died"
    );
    fight(json!({ "4": { "intState": 0 }, "5": { "intState": 0 } }));
    let reply = tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .unwrap();
    assert_eq!(
        reply,
        Ok(json!({ "items": [{ "type": "monsterDeath", "monMapId": 4 }], "lagged": false }))
    );
    call.reply.send(reply);

    let close = receive();
    let Request::Feeds(request @ F::Close { .. }) = close.request else {
        panic!("expected the feed to close, got {:?}", close.request);
    };
    close
        .reply
        .send(scripting::feeds::serve(&feeds, request).await);
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, [r#"{"type":"monsterDeath","monMapId":4}"#]);
}

#[test]
fn invalid_event_filters_fail_before_subscribing_or_triggering() {
    let folder = Folder::new(&[(
        "main.js",
        r#"import { Wait } from "mira";

export default function* () {
  let triggered = false;
  function* trigger() {
    triggered = true;
    return false;
  }
  for (const [field, filter] of [
    ["type", { type: "other" }],
    ["monMapId", { type: "monsterDeath", monMapId: "4" }],
    ["monMapId", { type: "monsterDeath", monMapId: null }],
    ["monMapId", { type: "message", monMapId: { number: "4" } }],
    ["self", { type: "afk", self: "false" }],
    ["username", { type: "playerJoined", username: true }],
    ["username", { type: "playerState", username: "", self: true }],
    ["map", { type: "mapJoined", map: " " }],
    ["text", { type: "message", text: "" }],
    ["state", { type: "playerState", state: "Dead" }],
    ["targetType", { type: "auraRemoved", targetType: "enemy" }],
    ["self", { type: "auraRemoved", self: true, targetType: "monster" }],
    ["targetId", { type: "auraAdded", self: true, targetId: 0 }],
    ["targetId", { type: "auraAdded", targetId: 1.5 }],
    ["itemId", { type: "itemDrop", itemId: 0 }],
    ["quantity", { type: "itemAdded", quantity: 2 ** 31 }],
    ["questId", { type: "questCompleted", questId: -(2 ** 31) - 1 }],
    ["icon", { type: "auraAdded", icon: { toJSON: () => null } }],
    ["icon", { type: "auraAdded", icon: "" }],
    ["duration", { type: "auraAdded", duration: "3.5" }],
    ["duration", { type: "auraAdded", duration: NaN }],
    ["duration", { type: "auraAdded", duration: Infinity }],
  ]) {
    const wait = Wait.forEvent(filter, { trigger });
    try {
      yield* wait;
    } catch (error) {
      if (error.message.includes(field)) continue;
      throw error;
    }
    throw new Error(`accepted ${field} on ${filter.type}`);
  }
  if (triggered) throw new Error("the trigger ran");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.js",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(player.seen(), [Seen::Ended]);
}

#[test]
fn an_undefined_event_filter_field_does_not_constrain_the_subscription() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Events, Packets } from "mira";

export default function* () {
  yield* Events.on({ type: "afk", self: true, afk: undefined }, () =>
    Packets.sendToServer("%xt%zm%afk%1%false%"),
  );
  yield* Effect.sleep("50 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let subscribe: scripting::events::Request = serde_json::from_value(json!({
        "op": "subscribe", "id": 1, "filter": { "type": "afk", "fields": [["self", true]] }
    }))
    .unwrap();
    let seen = player.seen();
    assert!(
        seen.iter().any(
            |seen| matches!(seen, Seen::Call(_, Request::Events(request)) if *request == subscribe)
        ),
        "{seen:?}"
    );
}

#[test]
fn stopping_during_subscribe_cancels_the_call_and_runs_cleanup() {
    for listen in [
        r#"Events.on({ type: "message" }, function* () {})"#,
        "Packets.on({}, function* () {})",
    ] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                r#"import {{ Events, Packets }} from "mira";

export default function* () {{
  try {{
    yield* {listen};
  }} finally {{
    console.log("cleanup");
  }}
}}
"#,
            ),
        )]);
        let (send, messages) = mpsc::channel();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |message| send.send(message).unwrap()),
        );
        let receive = || messages.recv_timeout(Duration::from_secs(5)).unwrap();
        let ToPlayer::Call(call) = receive() else {
            panic!("expected a subscription from {listen}");
        };
        started.run.stop();
        assert!(matches!(receive(), ToPlayer::Cancel { id, .. } if id == call.id));
        let finished = started.finish();
        assert_eq!(finished.outcome, Outcome::Stopped);
        assert_eq!(finished.logs, ["cleanup"], "{listen}");
        assert!(matches!(receive(), ToPlayer::Ended(_)));
    }
}

#[test]
fn interrupting_subscribe_closes_the_feed_before_the_script_continues() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber } from "effect";
import { Packets, Session } from "mira";

export default function* () {
  const pending = yield* Effect.forkChild(Packets.subscribe(), { startImmediately: true });
  yield* Fiber.interrupt(pending);
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Packets(PK::Subscribe { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(call, Request::Packets(PK::Subscribe { id, .. })),
                Seen::Cancel(cancelled),
                Seen::Call(_, Request::Feeds(F::Close { id: closed })),
                Seen::Call(_, Request::Session(scripting::session::Request::All)),
                Seen::Ended,
            ] if call == cancelled && id == closed
        ),
        "{seen:?}"
    );
}

#[test]
fn exiting_stops_listeners_and_closes_their_feeds_before_script_cleanup() {
    use scripting::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect } from "effect";
import { Events, Packets, Script, Session } from "mira";

export default function* () {
  const ready = yield* Deferred.make();
  let active = 0;
  function* handle() {
    try {
      if (++active === 3) yield* Deferred.succeed(ready, undefined);
      yield* Effect.never;
    } finally {
      active--;
    }
  }
  try {
    yield* Events.on({ type: "logout" }, handle);
    yield* Packets.on({}, handle);
    yield* Session.on("Leader", handle);
    yield* Deferred.await(ready);
    yield* Script.exit();
  } finally {
    console.log(active);
    yield* Session.getAll();
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { id: FeedId(1) }) => batch(json!([{ "type": "logout" }])),
            Request::Feeds(F::Next { id: FeedId(2) }) => batch(json!([server(
                json!({ "type": "json", "dataObj": { "cmd": "ct" } })
            )])),
            Request::Session(SE::Watch { .. }) => Some(Ok(json!({ "version": 1, "status": null }))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert!(matches!(finished.outcome, Outcome::Exited { .. }));
    assert_eq!(finished.logs, ["0"]);
    assert_feeds_closed_before_cleanup(&player);
}

#[test]
fn exiting_interrupts_a_handler_waiting_on_its_own_subscription() {
    use scripting::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Events, Packets, Script, Session } from "mira";

export default function* () {
  try {
    yield* Events.on({ type: "logout" }, function* () {
      const packets = yield* Packets.subscribe();
      yield* packets.take();
    });
    yield* Session.get("Leader");
    yield* Script.exit({ closeTab: true });
  } finally {
    yield* Session.getAll();
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, held| match request {
            Request::Feeds(F::Next { id: FeedId(1) }) => batch(json!([{ "type": "logout" }])),
            Request::Session(SE::Get { .. }) if held.is_empty() => None,
            Request::Feeds(F::Next { id: FeedId(2) }) => {
                if let Some(get) = held.pop() {
                    get.reply.send(Ok(json!(null)));
                }
                None
            }
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(
        finished.outcome,
        Outcome::Exited {
            logout: false,
            close_tab: true
        }
    );
    assert_eq!(player.held.lock().unwrap().len(), 1);
    assert_feeds_closed_before_cleanup(&player);
}

fn assert_feeds_closed_before_cleanup(player: &FakePlayer) {
    use scripting::session::Request as SE;
    use std::collections::HashSet;
    let seen = player.seen();
    let cleanup = seen
        .iter()
        .position(|seen| matches!(seen, Seen::Call(_, Request::Session(SE::All))))
        .expect("the generator ran its cleanup");
    let closed: HashSet<_> = seen[..cleanup]
        .iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Feeds(F::Close { id })) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(closed, HashSet::from([FeedId(1), FeedId(2)]), "{seen:?}");
}

#[test]
fn a_listener_started_in_a_wait_trigger_receives_events_after_the_wait_returns() {
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect } from "effect";
import { Events, Packets, Wait } from "mira";

export default function* () {
  const received = yield* Deferred.make();
  yield* Wait.forEvent({ type: "mapJoined" }, {
    trigger: function* () {
      yield* Events.on({ type: "message" }, ({ text }) => Deferred.succeed(received, text));
      return true;
    },
  });
  yield* Packets.sendToServer("%xt%zm%test%1%");
  console.log(yield* Effect.timeout(Deferred.await(received), "2 seconds"));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, held| match request {
            Request::Feeds(F::Next { id: FeedId(1) }) => {
                batch(json!([{ "type": "mapJoined", "map": "battleon" }]))
            }
            Request::Feeds(F::Next { .. }) => None,
            Request::Packets(PK::SendToServer { .. }) => {
                for call in held.drain(..) {
                    call.reply.send(
                        batch(json!([
                            { "type": "message", "text": "after", "monMapId": null }
                        ]))
                        .unwrap(),
                    );
                }
                Some(Ok(json!(true)))
            }
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["after"]);
}

#[test]
fn stopping_immediately_after_on_closes_feeds_before_the_first_read() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Events, Packets, Session } from "mira";

export default function* () {
  const messages = yield* Events.on({ type: "message" }, function* () {});
  yield* messages.stop();
  const packets = yield* Packets.on({}, function* () {});
  yield* packets.stop();
  const leader = yield* Session.on("Leader", function* () {});
  yield* leader.stop();
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Events(_)),
                Seen::Call(_, Request::Feeds(F::Close { id: FeedId(1) })),
                Seen::Call(_, Request::Packets(PK::Subscribe { .. })),
                Seen::Call(_, Request::Feeds(F::Close { id: FeedId(2) })),
                Seen::Call(_, Request::Session(scripting::session::Request::All)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn a_plain_event_handler_fails_the_script_and_runs_cleanup() {
    let finished = start(
        &Folder::new(&[(
            "main.js",
            r#"import { Effect } from "effect";
import { Events } from "mira";

export default function* () {
  try {
    yield* Events.on({ type: "message" }, ({ text }) => console.log(text));
    yield* Effect.never;
  } finally {
    console.log("cleanup");
  }
}
"#,
        )]),
        "main.js",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert!(
        failure(&finished.outcome)
            .0
            .contains("generator or an Effect")
    );
    assert_eq!(finished.logs, ["first", "cleanup"]);
}

#[test]
fn a_handler_can_stop_its_own_listener_before_the_next_buffered_event() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred } from "effect";
import { Events } from "mira";

export default function* () {
  const ended = yield* Deferred.make();
  const messages = yield* Events.on({ type: "message" }, function* ({ text }, self) {
    console.log(text);
    try {
      yield* self.stop();
      console.log("still running");
    } finally {
      yield* Deferred.succeed(ended, self);
    }
  });
  console.log(messages === (yield* Deferred.await(ended)));
  yield* messages.stop();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["first", "true"]);
}

#[test]
fn stopping_listeners_releases_their_feeds_and_watch_while_the_script_continues() {
    use scripting::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect } from "effect";
import { Events, Packets, Session } from "mira";

export default function* () {
  const session = yield* Session.on("Leader", function* () {});
  const packets = yield* Packets.on({}, function* () {});
  const started = yield* Deferred.make();
  const messages = yield* Events.on({ type: "message" }, function* ({ text }, self) {
    console.log(text);
    try {
      yield* Deferred.succeed(started, undefined);
      yield* Effect.never;
    } finally {
      console.log("cleaned up");
      yield* self.stop();
    }
  });
  yield* Deferred.await(started);
  yield* messages.stop();
  yield* messages.stop();
  console.log("messages stopped");
  yield* packets.stop();
  yield* session.stop();
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Session(SE::Watch { .. }) | Request::Feeds(F::Next { id: FeedId(1) }) => None,
            Request::Feeds(F::Next { id: FeedId(2) }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["first", "cleaned up", "messages stopped"]);
    let calls: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|message| match message {
            Seen::Call(_, Request::Feeds(F::Close { id: FeedId(2) })) => Some("close messages"),
            Seen::Call(_, Request::Feeds(F::Close { id: FeedId(1) })) => Some("close packets"),
            Seen::Cancel(_) => Some("cancel"),
            Seen::Call(_, Request::Session(SE::All)) => Some("continued"),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            "close messages",
            "cancel",
            "close packets",
            "cancel",
            "continued"
        ]
    );
}

#[test]
fn event_handlers_run_until_the_script_returns() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Events, Packets } from "mira";

export default function* () {
  yield* Events.on({ type: "afk", self: true, afk: true }, () =>
    Packets.sendToServer("%xt%zm%afk%1%false%"),
  );
  yield* Effect.sleep("50 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering({
            let delivered = std::sync::atomic::AtomicBool::new(false);
            move |request, _| match request {
                Request::Feeds(F::Next { .. })
                    if !delivered.swap(true, std::sync::atomic::Ordering::SeqCst) =>
                {
                    batch(json!([
                        { "type": "afk", "username": "player1", "self": true, "afk": true },
                    ]))
                }
                Request::Feeds(F::Next { .. }) => None,
                Request::Packets(PK::SendToServer { .. }) => Some(Ok(json!(true))),
                _ => Some(Ok(json!(null))),
            }
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    let sent: Vec<_> = seen
        .iter()
        .filter(|seen| {
            matches!(
                seen,
                Seen::Call(_, Request::Packets(PK::SendToServer { .. }))
            )
        })
        .collect();
    assert_eq!(
        sent,
        [&Seen::Call(
            3,
            Request::Packets(PK::SendToServer {
                packet: "%xt%zm%afk%1%false%".into()
            })
        )]
    );
    assert!(
        seen.iter()
            .any(|seen| matches!(seen, Seen::Call(_, Request::Feeds(F::Close { .. })))),
        "{seen:?}"
    );
}

#[test]
fn concurrent_session_takes_pick_up_after_the_version_they_last_saw() {
    use scripting::session::Request as SE;
    let player = FakePlayer::default();
    let leader = json!({
        "username": "Leader", "self": false, "script": null,
        "place": { "server": "Twilly", "map": "battleon", "room": 1234, "cell": "r2", "pad": "Left" },
    });
    let reply = leader.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber, Scheduler } from "effect";
import { Script, Session } from "mira";

export default function* () {
  console.log((yield* Session.getAll()).map((tab) => tab.username).join(","));
  console.log(`${(yield* Session.get("leader"))?.place?.map}`);
  const leader = yield* Session.subscribe("Leader");
  const pending = yield* Effect.forkChild(leader.take(), { startImmediately: true });
  yield* Fiber.interrupt(pending);
  const first = leader.take().pipe(Effect.provideService(Scheduler.MaxOpsBeforeYield, 4));
  const reading = yield* Effect.forkChild(first, { startImmediately: true });
  const changed = yield* leader.take();
  const current = yield* Fiber.join(reading);
  console.log(`${current?.username}`);
  const place = changed?.place;
  console.log(`${place?.map}-${place?.room} ${place?.cell}`);
  yield* Session.on("Other", function* (status) {
    console.log(`on ${status?.username ?? "none"}`);
  });
  yield* Script.sleep("100 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            Some(Ok(match request {
                Request::Session(SE::All) => json!([reply]),
                Request::Session(SE::Get { .. }) => reply.clone(),
                Request::Session(SE::Watch { username, after }) => match (username.as_str(), after)
                {
                    ("Leader", None) if held.is_empty() => return None,
                    ("Leader", None) => json!({ "version": 3, "status": null }),
                    ("Leader", Some(3)) => json!({ "version": 5, "status": reply }),
                    ("Other", None) => json!({ "version": 7, "status": null }),
                    ("Other", Some(7)) => return None,
                    other => panic!("unexpected watch {other:?}"),
                },
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "Leader",
            "battleon",
            "undefined",
            "battleon-1234 r2",
            "on none"
        ]
    );
    let watches: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Session(watch @ SE::Watch { .. })) => Some(watch),
            _ => None,
        })
        .collect();
    assert_eq!(
        watches,
        [
            ("Leader", None),
            ("Leader", None),
            ("Leader", Some(3)),
            ("Other", None),
            ("Other", Some(7))
        ]
        .map(|(username, after)| SE::Watch {
            username: username.into(),
            after
        })
    );
}

#[test]
fn cancelling_a_session_take_during_delivery_keeps_the_last_observed_cursor() {
    use scripting::session::Request as SE;
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Exit, Fiber, Scheduler } from "effect";
import { Session } from "mira";

export default function* () {
  for (let budget = 1; budget <= 16; budget++) {
    const leader = yield* Session.subscribe("Leader");
    // Let the watch start, then interrupt at each scheduling point as its reply arrives.
    let first;
    let steps = 0;
    const scheduler = new Scheduler.MixedScheduler();
    scheduler.shouldYield = (fiber) => {
      if (fiber !== first || ++steps !== budget) return false;
      first.interruptUnsafe();
      return true;
    };
    const take = leader.take().pipe(Effect.provideService(Scheduler.Scheduler, scheduler));
    first = yield* Effect.forkChild(take, { startImmediately: true });
    const second = yield* Effect.forkChild(leader.take(), { startImmediately: true });
    const exit = yield* Fiber.await(first);
    const status = yield* Fiber.join(second);
    if (Exit.isSuccess(exit) !== (status !== null)) throw new Error(`lost cursor at step ${budget}`);
    yield* leader.close();
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Session(SE::Watch { after: None, .. }) => {
                Some(Ok(json!({ "version": 5, "status": null })))
            }
            Request::Session(SE::Watch { after: Some(5), .. }) => {
                Some(Ok(json!({ "version": 6, "status": { "username": "Leader" } })))
            }
            other => panic!("unexpected {other:?}"),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
}

#[tokio::test]
#[ignore = "manual packet benchmark"]
async fn packet_pipeline_benchmark() {
    crate::automation::packet_bench::run(packet_feeds).await;
}

fn packet_feeds(events: &Events, count: u64) -> impl Fn() -> usize + use<> {
    use crate::scripting::{feeds, packets};
    use futures::FutureExt;

    let tab = feeds::Tab::default();
    let feeds = tab.feeds();
    let loader = FakeLoader::new(|callback, _| panic!("{callback} was called"));
    for id in 0..count {
        packets::serve(
            &loader,
            |wants| events.subscribe_unbounded(wants),
            &feeds,
            PK::Subscribe {
                id: FeedId(id),
                from: None,
                cmds: None,
            },
        )
        .unwrap();
    }
    tab.turn();
    move || {
        tab.turn();
        (0..count)
            .map(|id| {
                let request = F::Next { id: FeedId(id) };
                let result = feeds::serve(&feeds, request)
                    .now_or_never()
                    .unwrap()
                    .unwrap();
                assert_eq!(result["lagged"], false);
                result["items"].as_array().unwrap().len()
            })
            .sum()
    }
}
