use super::*;
use crate::{
    automation::{
        config::{BoostPatch, DropPatch, QuestPatch, SettingsPatch},
        watchdog::WatchdogAction,
    },
    bridge::{Event, Events, Value},
    domain::{rooms::Rooms, testing::FakeLoader},
    scripting::{
        self, OperationError,
        auth::Request as A,
        automation::{
            Change, ReloginRequest as AR, RulePatch, ScriptOptionsRequest as SO,
            SettingsRequest as GS,
        },
        bank::Request as B,
        combat::Request as C,
        drops::Request as D,
        environment::{BoostRequest as BR, DropRequest as DR, QuestRequest as QR},
        flash::Request as FL,
        house::Request as H,
        http::{Method as HM, Request as HR},
        inventory::{Request as I, TempRequest as T},
        items::Request as IT,
        player::Request as P,
        players::Request as PL,
        quests::Request as Q,
        script::Request as SC,
        shops::Request as S,
        world::Request as W,
    },
};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[test]
fn invalid_wait_callbacks_throw_a_catchable_type_error() {
    let finished = run(&[(
        "main.js",
        r#"import { Wait } from "mira";

export default function* () {
  for (const condition of [() => true, async () => true, async function* () {}]) {
    try {
      yield* Wait.until(condition);
    } catch (error) {
      console.log(error instanceof TypeError);
    }
  }
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true", "true", "true"]);
}

#[test]
fn waiting_until_a_condition_holds_checks_it_right_away_and_then_on_each_interval() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Wait } from "mira";

export default function* () {
  const already = yield* Wait.until(() => Effect.succeed(true), { interval: "1 hour" });
  let checks = 0;
  const met = yield* Wait.until(function* () {
    return ++checks === 3;
  }, { interval: "10 millis" });
  const timedOut = yield* Wait.until(() => Effect.succeed(false), { interval: "10 millis", timeout: "50 millis" });
  console.log(already, met, checks, timedOut);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true true 3 false"]);
    assert!(finished.elapsed >= Duration::from_millis(70));
}

#[test]
fn a_bank_batch_moves_one_item_at_a_time_like_the_game() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Bank } from "mira";

export default function* () {
  console.log(JSON.stringify(yield* Bank.depositBatch(["Gem", "Ore", { itemId: 3 }])));
}
"#,
    )]);
    let player = FakePlayer::default();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let sends = sent.clone();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(move |request, _| match request {
            Request::Bank(B::Deposit { query }) => {
                let mut sent = sends.lock().unwrap();
                sent.push(Instant::now());
                (sent.len() > 1).then(|| {
                    Ok(json!(
                        *query != crate::domain::inventory::ItemQuery::Name("Ore".into())
                    ))
                })
            }
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the first deposit never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(50));
    let first = player.held.lock().unwrap().pop().unwrap();
    let answered = Instant::now();
    first.reply.send(Ok(json!(true)));
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["[true,false,true]"]);
    let sent = sent.lock().unwrap();
    let [_, second, third] = sent.as_slice() else {
        panic!("deposits were sent {} times", sent.len());
    };
    assert!(*second >= answered + Duration::from_millis(150));
    assert!(*third >= *second + Duration::from_millis(150));
}

#[test]
fn a_script_drives_the_game_through_the_mira_module() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player } from "mira";

export default function* () {
  yield* Player.joinMap("battleon", { cell: "r2" });
  console.log(`${yield* Player.getMap()} ${yield* Player.getHp()} ${yield* Player.getState()}`);
  console.log(`${yield* Player.getAcs()} ACs`);
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Player(P::JoinMap { .. }) => json!(true),
                Request::Player(P::Map) => json!("battleon"),
                Request::Player(P::Hp) => json!(1200),
                Request::Player(P::State) => json!("idle"),
                Request::Player(P::Acs) => json!(1250),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["battleon 1200 idle", "1250 ACs"]);
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Player(P::JoinMap {
                    map: "battleon".into(),
                    cell: Some("r2".into()),
                    pad: None,
                    rooms: None
                })
            ),
            Seen::Call(2, Request::Player(P::Map)),
            Seen::Call(3, Request::Player(P::Hp)),
            Seen::Call(4, Request::Player(P::State)),
            Seen::Call(5, Request::Player(P::Acs)),
            Seen::Ended,
        ]
    );
}

fn assert_script_requests(source: &str, expected: serde_json::Value) {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[("main.ts", source)]),
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        serde_json::from_value::<Vec<Request>>(expected).unwrap()
    );
}

#[test]
fn extra_fields_in_options_and_queries_cannot_override_arguments() {
    let by_name =
        json!({ "domain": "inventory", "op": "contains", "query": "Blade", "quantity": 2 });
    let by_item = json!({ "domain": "shops", "op": "item", "query": { "itemId": 7 } });
    assert_script_requests(
        r#"import { Drops, Inventory, Player, Quests, Shops } from "mira";

export default function* () {
  const destination = { map: "other", cell: "Enter", pad: "Spawn", rooms: { kind: "public" }, label: "home" };
  yield* Player.joinMap("battleon", destination);
  const faction = { factionId: 20, name: "Arcangrove", timestamp: 1n };
  yield* Player.factions.getRank(faction);
  const item = { itemId: 7, name: "Blade", timestamp: 1n };
  yield* Inventory.equip(item, { wear: true });
  yield* Drops.register([item]);
  for (const id of [undefined, null, "unknown"]) {
    const byName = { itemId: id, name: "Blade", quantity: 2 };
    yield* Inventory.contains(byName);
    const byItem = { shopItemId: id, itemId: 7 };
    yield* Shops.getItem(byItem);
  }
  const order = { quantity: 2, query: "other", price: 100 };
  yield* Shops.sell(item, order);
  const selector = { enhancement: "forge", slot: "helm" } as const;
  yield* Shops.enhanceItem(item, selector);
  const quest = { questId: 13, rewardItemId: 7, name: "Reward" };
  yield* Quests.register([quest]);
  yield* Quests.complete(14, quest);
}
"#,
        json!([
            { "domain": "player", "op": "joinMap", "map": "battleon", "cell": "Enter", "pad": "Spawn" },
            { "domain": "player", "op": "factionRank", "query": { "factionId": 20 } },
            { "domain": "inventory", "op": "equip", "query": { "itemId": 7 }, "wear": true },
            { "domain": "dropRegistry", "op": "register", "items": [{ "itemId": 7 }] },
            by_name, by_item,
            by_name, by_item,
            by_name, by_item,
            { "domain": "shops", "op": "sell", "query": { "itemId": 7 }, "quantity": 2 },
            { "domain": "shops", "op": "enhanceItem", "query": { "itemId": 7 }, "enhancement": "forge" },
            { "domain": "questRegistry", "op": "register", "quests": [{ "questId": 13, "rewardItemId": 7 }] },
            { "domain": "quests", "op": "complete", "questId": 14, "rewardItemId": 7 }
        ]),
    );
}

#[test]
fn patches_ignore_extra_fields_and_preserve_explicit_resets() {
    assert_script_requests(
        r#"import { AutoRelogin, Script, Settings } from "mira";

export default function* () {
  const settings = { customName: null, hidePlayers: false, temporary: true, label: "defaults" };
  yield* Settings.update(settings);
  const relogin = { enabled: true, server: null, label: "reconnect" };
  yield* AutoRelogin.update(relogin);
  yield* AutoRelogin.update({ retries: 0 });
  const rooms = { kind: "private", room: null, timestamp: 1n } as const;
  const stalled = { minutes: 15, enabled: true };
  const every = { action: null, enabled: false };
  const options = { rooms, stalled, every, label: "farm" };
  yield* Script.options.update(options);
  const open = { kind: "public", room: 4242 } as const;
  yield* Script.options.update({ rooms: open });
}
"#,
        json!([
            { "domain": "settings", "op": "update", "customName": null, "hidePlayers": false },
            { "domain": "autoRelogin", "op": "update", "enabled": true, "server": null },
            { "domain": "autoRelogin", "op": "update", "retries": 0 },
            { "domain": "scriptOptions", "op": "update", "rooms": { "kind": "private", "room": null },
              "stalled": { "minutes": 15 }, "every": { "action": null } },
            { "domain": "scriptOptions", "op": "update", "rooms": { "kind": "public" } }
        ]),
    );
}

#[test]
fn combat_and_event_filters_only_send_fields_for_the_selected_variant() {
    let conditions = json!([
        { "type": "mp", "atLeast": 10 },
        { "type": "aura", "on": "target", "name": "Focus", "measure": "value", "atMost": 0 }
    ]);
    assert_script_requests(
        r#"import { Combat, Events } from "mira";

export default function* () {
  const monster = { monMapId: 5, name: "Boss", timestamp: 1n };
  const trigger = { includes: "prepares", skill: 2, label: "interrupt" } as const;
  const when = [
    { type: "mp", atMost: undefined, atLeast: 10, of: "me", timestamp: 1n },
    { type: "aura", on: "target", name: "Focus", measure: "value", atMost: 0, label: "missing" },
  ] as const;
  const step = { skill: 1, when, onCooldown: "skip", pauseAfter: "1 second", label: "attack" } as const;
  const profile = { onCooldown: "wait", triggers: [trigger], priority: [step], steps: [step], name: "solo" } as const;
  const options = { profile, targetPriority: [monster], query: "other", label: "fight" };
  yield* Combat.kill(monster, options);
  const filter = { type: "monsterDeath", monMapId: 5, name: "Boss", label: "kill" } as const;
  const deaths = yield* Events.subscribe(filter);
  yield* deaths.close();
}
"#,
        json!([
            {
                "domain": "combat", "op": "kill", "query": { "monMapId": 5 },
                "targetPriority": [{ "monMapId": 5 }],
                "profile": {
                    "onCooldown": "wait", "triggers": [{ "includes": "prepares", "skill": 2 }],
                    "priority": [{ "skill": 1, "pauseAfter": 1000, "when": conditions }],
                    "steps": [{ "skill": 1, "pauseAfter": 1000, "onCooldown": "skip", "when": conditions }]
                }
            },
            { "domain": "events", "op": "subscribe", "id": 1,
              "filter": { "type": "monsterDeath", "fields": [["monMapId", { "number": "5" }]] } },
            { "domain": "feeds", "op": "close", "id": 1 }
        ]),
    );
}

fn room_call(map: &str, room: u32, callback: &str, args: &[Value]) -> Value {
    use crate::domain::testing::{readiness, value};

    match callback {
        "player.getReadiness" => readiness(true, true, true),
        "player.getMap" => Value::String(map.into()),
        "world.getAreaName" => Value::String(format!("{map}-{room}")),
        "player.getCell" => Value::String("Enter".into()),
        "world.isCellReady" | "world.isActionAvailable" => Value::Bool(true),
        "player.isAlive" => Value::Bool(true),
        "player.getLevel" => Value::Number(100.0),
        "player.getAvatarState" => Value::Number(1.0),
        "inventory.getItem" => value(json!({ "itemId": 5, "slot": "Weapon" })),
        "player.isMember" => Value::Bool(false),
        other => panic!("unexpected call {other} {args:?}"),
    }
}

fn in_private_room(map: &'static str, destination: &'static str) -> FakeLoader {
    FakeLoader::new(move |callback, args| {
        Ok(match callback {
            "player.joinMap" => {
                assert_eq!(args, [destination.into(), "Enter".into(), "Spawn".into()]);
                Value::Undefined
            }
            "shops.isOpen" => Value::Bool(true),
            "shops.getShop" => Value::Null,
            _ => room_call(map, 20000, callback, args),
        })
    })
}

#[tokio::test(start_paused = true)]
async fn joining_a_public_room_leaves_a_private_room_on_the_same_map() {
    let events = Events::default();
    let viewer = crate::domain::roster::Roster::default().seat().viewer();
    for (settings, chosen, map, transfer) in [
        (Rooms::Public, None, "yulgar", true),
        (Rooms::default(), Some(Rooms::Public), "yulgar", true),
        (Rooms::Public, Some(Rooms::default()), "yulgar", false),
        (Rooms::Public, None, "yulgar-20000", false),
    ] {
        let loader = in_private_room("Yulgar", "yulgar");
        let result = scripting::player::serve(
            &loader,
            |wants| events.subscribe(wants),
            settings,
            &viewer,
            P::JoinMap {
                map: map.into(),
                cell: None,
                pad: None,
                rooms: chosen,
            },
        )
        .await;
        assert_eq!(loader.count("player.joinMap"), usize::from(transfer));
        assert_eq!(
            result,
            Ok(json!(!transfer)),
            "an unanswered transfer must fail"
        );
        assert_eq!(loader.count("player.getMap"), 1);
        assert_eq!(loader.count("world.getAreaName"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn enhancements_follow_the_script_room_setting_on_the_same_map() {
    let events = Events::default();
    let pinned = Rooms::Private {
        room: Some(4242.try_into().unwrap()),
    };
    for (map, rooms, destination, enhancement, special) in [
        ("forge", pinned, Some("forge-4242"), "forge", None),
        ("forge", Rooms::default(), None, "forge", None),
        (
            "museum",
            Rooms::Public,
            Some("museum"),
            "lucky",
            Some("spiral carve"),
        ),
    ] {
        let loader = in_private_room(map, destination.unwrap_or_default());
        let result = scripting::shops::serve(
            &loader,
            |wants| events.subscribe(wants),
            rooms,
            S::EnhanceItem {
                query: crate::domain::inventory::ItemQuery::Name("Sword".into()),
                enhancement: enhancement.into(),
                special: special.map(str::to_owned),
            },
        )
        .await;
        assert_eq!(result, Ok(json!(false)), "{rooms:?}");
        assert_eq!(
            loader.count("player.joinMap"),
            usize::from(destination.is_some())
        );
        assert_eq!(
            loader.count("shops.isOpen"),
            usize::from(destination.is_none())
        );
        assert_eq!(loader.count("player.getMap"), 1);
        assert_eq!(loader.count("world.getAreaName"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_script_enhances_after_changing_rooms_on_the_same_map() {
    use std::{cell::Cell, rc::Rc};

    use crate::{automation::settings::Automation, domain::testing::value};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script, Shops, World } from "mira";

export default function* () {
  yield* Script.options.update({ rooms: { kind: "private", room: 4242 } });
  const enhanced = yield* Shops.enhanceItem("Sword", { enhancement: "forge" });
  console.log(enhanced, yield* World.getRoomNumber());
}
"#,
    )]);
    let (send, messages) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| send.send(message).unwrap()),
    );
    let room = Rc::new(Cell::new(20000));
    let current = room.clone();
    let mut open = false;
    let loader = FakeLoader::new(move |callback, args| {
        Ok(match callback {
            "player.joinMap" => {
                assert_eq!(args, ["forge-4242".into(), "Enter".into(), "Spawn".into()]);
                Value::Undefined
            }
            "player.hasAvatar" => Value::Bool(true),
            "world.getCells" => value(json!(["Enter"])),
            "shops.isOpen" => Value::Bool(open),
            "shops.close" => Value::Bool(false),
            "shops.load" => {
                assert_eq!(args, [Value::Number(2142.0)]);
                open = true;
                Value::Undefined
            }
            "shops.getShop" if open => value(json!({
                "id": 2142,
                "items": [{
                    "shopItemId": 7, "itemId": 1007, "category": "Enhancement",
                    "slot": "Weapon", "patternId": 10, "level": 100
                }]
            })),
            "shops.canEnhance" => Value::Bool(true),
            "shops.enhance" => {
                assert_eq!(
                    args,
                    [value(json!({ "shopItemId": 7 })), Value::Number(5.0)]
                );
                Value::Bool(true)
            }
            _ => room_call("forge", current.get(), callback, args),
        })
    });
    let automation = Automation::default();
    let events = Events::default();
    let publish = |data: serde_json::Value| {
        events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        });
    };
    while let ToPlayer::Call(call) = messages.recv_timeout(Duration::from_secs(5)).unwrap() {
        let subscribe = |wants| events.subscribe(wants);
        let reply = match call.request {
            Request::ScriptOptions(request) => {
                scripting::automation::serve_script_options(&automation, request)
            }
            Request::Shops(request) => {
                let mut enhance = std::pin::pin!(scripting::shops::serve(
                    &loader,
                    subscribe,
                    automation.scripts().rooms,
                    request
                ));
                assert!(futures::poll!(&mut enhance).is_pending());
                assert_eq!(loader.count("player.joinMap"), 1);
                assert!(!loader.calls().iter().any(|call| call.starts_with("shops.")));

                room.set(4242);
                publish(json!({
                    "cmd": "moveToArea", "strMapName": "forge", "areaName": "forge-4242"
                }));
                assert!(futures::poll!(&mut enhance).is_pending());
                assert_eq!(loader.count("shops.load"), 1);
                assert_eq!(loader.count("shops.enhance"), 1);

                publish(json!({
                    "cmd": "enhanceItemShop", "ItemIDs": [5], "EnhPID": 10, "ProcID": 0
                }));
                enhance.await
            }
            Request::World(request) => scripting::world::serve(&loader, subscribe, request).await,
            other => panic!("unexpected {other:?}"),
        };
        call.reply.send(reply);
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true 4242"]);
}

#[tokio::test]
async fn scripts_can_list_factions_read_one_and_check_rank_requirements() {
    use crate::{
        bridge::Value,
        domain::{roster::Roster, testing::value},
    };

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player } from "mira";

export default function* () {
  const all = yield* Player.factions.getAll();
  console.log(all[0].factionId, all[0].name);
  const faction = yield* Player.factions.get("  ArCanGrove ");
  if (!faction) throw new Error("Expected Arcangrove");
  console.log(faction.factionId, faction.name, faction.rank, faction.rep);
  const query = { factionId: faction.factionId };
  console.log(yield* Player.factions.getRank(query), yield* Player.factions.getRep(query));
  for (const rank of [6, 7, 8]) console.log(yield* Player.factions.hasRank(query, rank));
  console.log(yield* Player.factions.get("Missing"), yield* Player.factions.hasRank("Missing"));
}
"#,
    )]);
    let (send, messages) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            let _ = send.send(message);
        }),
    );
    let loader = FakeLoader::new(|callback, args| {
        Ok(match (callback, args) {
            ("player.getFactions", []) => value(json!([{ "FactionID": 8, "sName": "Good" }])),
            ("player.getFaction", [Value::String(name)]) if name == "arcangrove" => value(json!({
                "FactionID": "20", "sName": "Arcangrove", "iRank": 7, "iRep": 80000
            })),
            ("player.getFactionRank", [Value::Number(20.0)]) => Value::Number(7.0),
            ("player.getFactionRep", [Value::Number(20.0)]) => Value::Number(80000.0),
            ("player.getFaction", [Value::String(name)]) if name == "missing" => Value::Null,
            ("player.getFactionRank", [Value::String(name)]) if name == "missing" => {
                Value::Number(0.0)
            }
            _ => panic!("unexpected {callback} {args:?}"),
        })
    });
    let events = Events::default();
    let viewer = Roster::default().seat().viewer();
    while let ToPlayer::Call(call) = messages.recv_timeout(Duration::from_secs(5)).unwrap() {
        let Request::Player(request) = call.request else {
            panic!("unexpected {:?}", call.request);
        };
        call.reply.send(
            scripting::player::serve(
                &loader,
                |wants| events.subscribe(wants),
                Rooms::Public,
                &viewer,
                request,
            )
            .await,
        );
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "8 Good",
            "20 Arcangrove 7 80000",
            "7 80000",
            "true",
            "true",
            "false",
            "null false"
        ]
    );
    assert_eq!(loader.count("player.getFactions"), 1);
    assert_eq!(loader.total_calls(), 9);
}

#[test]
fn auth_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Auth } from "mira";

export default function* () {
  yield* Auth.isLoggedIn();
  yield* Auth.getUsername();
  yield* Auth.getServer();
  yield* Auth.getServers();
  yield* Auth.logout();
  yield* Auth.login();
  yield* Auth.connect("Twilly");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            A::LoggedIn,
            A::Username,
            A::Server,
            A::Servers,
            A::Logout,
            A::Login,
            A::Connect {
                server: "Twilly".into()
            },
        ]
        .map(Request::Auth)
    );
}

#[test]
fn automation_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { AutoRelogin, Script, Settings } from "mira";

export default function* () {
  yield* Script.options.get();
  yield* Script.options.update({ safeStartStop: false, rooms: { kind: "private", room: 4242 } });
  yield* Script.options.update({ stalled: { action: "relogin" }, every: { action: null, minutes: 30 } });
  yield* AutoRelogin.get();
  yield* AutoRelogin.update({ enabled: true, server: null, delaySeconds: 10 });
  yield* Settings.get();
  yield* Settings.update({ hidePlayers: true, walkSpeed: 12, customGuild: null, antiCounter: false, antiAfk: true, autoZone: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Request::ScriptOptions(SO::Get),
            Request::ScriptOptions(SO::Update {
                safe_start_stop: Some(false),
                restart_after_reconnect: None,
                rooms: Some(Rooms::Private {
                    room: Some(4242.try_into().unwrap()),
                }),
                stalled: None,
                every: None,
            }),
            Request::ScriptOptions(SO::Update {
                safe_start_stop: None,
                restart_after_reconnect: None,
                rooms: None,
                stalled: Some(RulePatch {
                    action: Some(Some(WatchdogAction::Relogin)),
                    minutes: None,
                }),
                every: Some(RulePatch {
                    action: Some(None),
                    minutes: Some(30),
                }),
            }),
            Request::AutoRelogin(AR::Get),
            Request::AutoRelogin(AR::Update {
                enabled: Some(true),
                server: Some(None),
                delay_seconds: Some(10),
                retries: None,
                backoff_seconds: None,
                backoff_cap_seconds: None,
            }),
            Request::Settings(GS::Get),
            Request::Settings(GS::Update(Change {
                temporary: false,
                patch: SettingsPatch {
                    hide_players: Some(true),
                    walk_speed: Some(12),
                    custom_guild: Some(None),
                    anti_counter: Some(false),
                    anti_afk: Some(true),
                    auto_zone: Some(true),
                    ..Default::default()
                }
            })),
        ]
    );
}

#[test]
fn http_requests_reach_the_player_typed_and_fail_with_tagged_errors() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Http from "mira/http";

function* fetchJson(url: string) {
  return yield* Http.json(yield* Http.request(url));
}

export default function* () {
  const response = yield* Http.request("https://example.com/item", { method: "POST", json: { a: 1 }, timeout: "5 seconds" });
  const item = yield* Http.json(response);
  console.log(`${response.ok} ${response.headers["x-a"]} ${JSON.stringify(item)}`);
  let reads = 0;
  yield* Http.request("https://example.com/item", {
    method: "POST",
    headers: { "Content-Type": "application/merge-patch+json" },
    get json() { return ++reads === 1 ? null : undefined; },
  });
  for (const path of ["missing", "html"]) {
    try {
      yield* fetchJson(`https://example.com/${path}`);
    } catch (error) {
      if (!(error instanceof Http.ResponseError)) throw error;
      console.log(`${error._tag} ${error.reason} ${error.response.status}`);
    }
  }
  try {
    yield* Http.request("https://example.com/down", { headers: { "Content-Type": "text/plain" }, body: "x" });
  } catch (error) {
    if (!(error instanceof Http.RequestError)) throw error;
    console.log(`${error._tag} ${error.reason} ${error.url} ${error.message}`);
  }
  const cyclic: { self?: unknown } = {};
  cyclic.self = cyclic;
  const invalid = [1n, cyclic, () => 1, Symbol(), { toJSON: () => undefined }, undefined];
  for (const options of [...invalid.map(json => ({ json })), { timeout: NaN }]) {
    try {
      yield* Http.request("https://example.com/invalid", options);
    } catch (error) {
      if (error instanceof Http.RequestError && error.reason === "invalidRequest") continue;
      throw error;
    }
    throw new Error("sent an invalid request");
  }
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            let Request::Http(request) = request else {
                return None;
            };
            let (status, text) = match request.url.rsplit('/').next().unwrap() {
                "item" => (200, r#"{"id":7}"#),
                "missing" => (404, ""),
                "html" => (200, "<html>"),
                _ => {
                    return Some(Ok(
                        json!({ "ok": false, "reason": "network", "message": "connection refused" }),
                    ));
                }
            };
            Some(Ok(json!({
                "ok": true,
                "status": status,
                "url": request.url,
                "headers": { "x-a": "b" },
                "text": text,
            })))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"true b {"id":7}"#,
            "ResponseError status 404",
            "ResponseError invalidJson 200",
            "RequestError network https://example.com/down connection refused",
        ]
    );
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let get = |path: &str| HR {
        url: format!("https://example.com/{path}"),
        method: HM::Get,
        headers: Default::default(),
        body: None,
        timeout_ms: None,
    };
    assert_eq!(
        requests,
        [
            HR {
                method: HM::Post,
                headers: [("content-type".into(), "application/json".into())].into(),
                body: Some(r#"{"a":1}"#.into()),
                timeout_ms: Some(5000.into()),
                ..get("item")
            },
            HR {
                method: HM::Post,
                headers: [("Content-Type".into(), "application/merge-patch+json".into())].into(),
                body: Some("null".into()),
                ..get("item")
            },
            get("missing"),
            get("html"),
            HR {
                headers: [("Content-Type".into(), "text/plain".into())].into(),
                body: Some("x".into()),
                ..get("down")
            },
        ]
        .map(Request::Http)
    );
}

#[test]
fn a_script_reads_back_the_files_it_writes_and_fails_with_tagged_errors() {
    let folder = Folder::new(&[
        (
            "main.ts",
            r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

const Save = S.object({ runs: S.number() });

export default function* () {
  const fresh = yield* Fs.readJson("farm/save.json", Save);
  yield* Fs.writeJson("farm/save.json", { runs: (fresh?.runs ?? 2) + 1 });
  const save = yield* Fs.readJson("farm/save.json", Save);
  console.log(`${fresh} ${save?.runs} ${JSON.stringify(yield* Fs.readJson("farm/save.json"))}`);
  yield* Fs.write("farm/note.txt", "hi");
  yield* Fs.append("farm/log.txt", "one\n");
  yield* Fs.append("farm/log.txt", "two\n");
  console.log(JSON.stringify(yield* Fs.read("farm/log.txt")));
  const entries = yield* Fs.list("farm");
  console.log(entries.map((entry) => `${entry.name} ${entry.kind} ${entry.size}`).join(", "));
  const top = (yield* Fs.list()).map((entry) => `${entry.name} ${entry.kind}`).join(", ");
  const note = yield* Fs.stat("farm/note.txt");
  console.log(`${top}; ${note?.name} ${note?.size} ${Math.abs(Date.now() - (note?.modified ?? 0)) < 60_000}`);
  yield* Fs.remove("farm/log.txt");
  console.log(`${yield* Fs.exists("farm/note.txt")} ${yield* Fs.exists("farm/log.txt")} ${yield* Fs.read("farm/log.txt")}`);
  for (const attempt of [
    () => Fs.readJson("farm/broken.json"),
    () => Fs.readJson("farm/old.json", Save),
    () => Fs.read("../main.ts"),
    () => Fs.read("farm"),
    () => Fs.writeJson("farm/save.json", 1n),
    () => Fs.writeJson("farm/save.json", undefined),
  ]) {
    try {
      yield* attempt();
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(`${error._tag} ${error.reason} ${error.path}`);
    }
  }
}
"#,
        ),
        ("data/farm/broken.json", "{"),
        ("data/farm/old.json", r#"{"count":2}"#),
    ]);
    let data = folder.0.join("data");
    let root = data.clone();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(scripting::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"undefined 3 {"runs":3}"#,
            r#""one\ntwo\n""#,
            "broken.json file 1, log.txt file 8, note.txt file 2, old.json file 11, save.json file 16",
            "farm folder; note.txt 2 true",
            "true false undefined",
            "FileError invalidJson farm/broken.json",
            "FileError invalidShape farm/old.json",
            "FileError invalidPath ../main.ts",
            "FileError notFile farm",
            "FileError invalidJson farm/save.json",
            "FileError invalidJson farm/save.json",
        ]
    );
    assert_eq!(
        fs::read_to_string(data.join("farm/save.json")).unwrap(),
        "{\n  \"runs\": 3\n}\n"
    );
}

#[test]
fn an_inherited_ok_cannot_turn_a_failed_call_into_a_success() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player } from "mira";

export default function* () {
  Object.defineProperty(Object.prototype, "ok", { value: 10, writable: true });
  yield* Player.getHp();
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|_, _| Some(Err(OperationError::Refused("disconnected")))),
    )
    .finish();
    assert!(failure(&finished.outcome).0.contains("disconnected"));
}

#[test]
fn quest_replies_distinguish_a_missing_choice_from_a_void_action() {
    use crate::automation::settings::Automation;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Quests } from "mira";

export default function* () {
  yield* Quests.register([7, { questId: 8, rewardItemId: 50 }]);
  const [first, second] = yield* Quests.getRegistered();
  console.log(first.questId, first.rewardItemId === null, second.rewardItemId);
  console.log((yield* Quests.unregister([7])) === undefined);
  console.log((yield* Quests.unregisterAll()) === undefined);
}
"#,
    )]);
    let tab = Automation::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| {
            let Request::QuestRegistry(request) = request else {
                panic!("unexpected request {request:?}");
            };
            Some(scripting::environment::serve_quests(
                &tab,
                RunId(1),
                request.clone(),
            ))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["7 true 50", "true", "true"]);
}

#[test]
fn script_edits_take_one_call_each_and_only_temporary_changes_end_with_the_run() {
    use crate::automation::settings::Automation;

    let temporary = "{ temporary: true }";
    for (options, end) in [
        ("undefined", "return"),
        ("{}", "return"),
        ("{ temporary: false }", "return"),
        (temporary, "return"),
        (temporary, "yield* Script.exit()"),
        (temporary, "throw new Error('failed')"),
        (temporary, "yield* Script.sleep('1 minute')"),
        (temporary, "while (true) {}"),
    ] {
        let automation = Automation::default();
        let mut calls = scripting::Calls::new(
            crate::worker::LocalTasks::new(|task| {
                task.run();
            }),
            automation.clone(),
        );
        let source = r#"import { Settings, Drops, Quests, Player, Script } from "mira";

export default function* () {
  const options = OPTIONS;
  const settings = yield* Settings.update({ hidePlayers: true, frameRate: 75 }, options);
  const dropResult = yield* Drops.register(["Gem"], options);
  const drops = yield* Drops.configure({ rejectOthers: true }, options);
  const questResult = yield* Quests.register([7, { questId: 8, rewardItemId: 50 }], options);
  const quests = yield* Quests.configure({ acceptRewards: true }, options);
  const boostResult = yield* Player.boosts.register(["XP Boost"], options);
  const boosts = yield* Player.boosts.configure({ enabled: false }, options);
  if (dropResult !== undefined || questResult !== undefined || boostResult !== undefined) {
    throw new Error(`register returned drops=${dropResult} quests=${questResult} boosts=${boostResult}`);
  }
  if (settings.frameRate !== 60 || settings.walkSpeed !== 8 || !settings.hidePlayers ||
      !drops.enabled || !drops.rejectOthers || !quests.enabled || !quests.acceptRewards ||
      boosts.enabled !== false) throw new Error("unexpected config");
  END
}
"#
        .replace("OPTIONS", options)
        .replace("END", end);
        let folder = Folder::new(&[("main.ts", &source)]);
        let (player, messages) = mpsc::channel();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |msg| player.send(msg).unwrap()),
        );
        let next = || messages.recv_timeout(Duration::from_secs(10)).unwrap();
        for _ in 0..7 {
            let tab = automation.clone();
            calls.handle(next(), |call, _| async move {
                let reply = match call.request {
                    Request::Settings(r) => {
                        scripting::automation::serve_settings(&tab, call.run, r)
                    }
                    Request::QuestRegistry(r) => {
                        scripting::environment::serve_quests(&tab, call.run, r)
                    }
                    Request::DropRegistry(r) => {
                        scripting::environment::serve_drops(&tab, call.run, r)
                    }
                    Request::BoostRegistry(r) => {
                        scripting::environment::serve_boosts(&tab, call.run, r)
                    }
                    request => panic!("unexpected request {request:?}"),
                };
                call.reply.send(reply);
            });
        }
        let check_edits = || {
            let game = automation.game_settings();
            assert!(game.hide_players);
            assert_eq!(automation.effective_frame_rate(&game), Some(60));
            assert!(automation.drops().config.reject_others);
            assert_eq!(json!(automation.drops().items), json!(["Gem"]));
            assert_eq!(
                json!(automation.quests().quests),
                json!([
                    { "questId": 7, "rewardItemId": null },
                    { "questId": 8, "rewardItemId": 50 }
                ])
            );
            assert!(automation.quests().config.accept_rewards);
            assert!(!automation.boosts().config.enabled);
            assert_eq!(json!(automation.boosts().items), json!(["XP Boost"]));
        };
        check_edits();
        match end {
            "return" => assert_eq!(started.finish().outcome, Outcome::Completed),
            "yield* Script.exit()" => {
                assert!(matches!(started.finish().outcome, Outcome::Exited { .. }))
            }
            "throw new Error('failed')" => {
                assert_eq!(failure(&started.finish().outcome).0, "failed")
            }
            "yield* Script.sleep('1 minute')" => {
                started.run.stop();
                assert_eq!(started.finish().outcome, Outcome::Stopped);
            }
            _ => drop(started.run),
        }
        let ended = next();
        assert!(matches!(ended, ToPlayer::Ended(_)));
        calls.handle(ended, |_, _| async { unreachable!() });
        if options == temporary {
            assert_eq!(automation.game_settings(), Default::default());
            assert_eq!(automation.frame_rate(), None);
            assert_eq!(automation.drops(), Default::default());
            assert_eq!(automation.quests(), Default::default());
            assert_eq!(automation.boosts(), Default::default());
        } else {
            check_edits();
        }
    }
}

#[test]
fn script_status_replaces_one_line_without_game_calls_or_log_entries() {
    for (last, expected) in [
        (
            r#""  18/50\n Bone\tDust  ""#,
            Some("18/50 Bone Dust".to_owned()),
        ),
        (r#""🌙".repeat(100)"#, Some("🌙".repeat(96))),
        (r#""🌙".slice(1)"#, Some("�".to_owned())),
        ("18", Some("18".to_owned())),
        (r#"" \t ""#, None),
        ("null", None),
    ] {
        let script = format!(
            r#"import {{ Script }} from "mira";
export default function* () {{
  yield* Script.status("Starting");
  yield* Script.status({last});
  Script.status("Not yielded");
}}"#
        );
        let folder = Folder::new(&[("main.ts", &script)]);
        let player = FakePlayer::default();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(null)))),
        );
        let activity = started.run.activity.clone();
        let finished = started.finish();
        assert_eq!(finished.outcome, Outcome::Completed);
        assert_eq!(*activity.borrow(), expected);
        assert!(finished.logs.is_empty());
        assert_eq!(player.seen(), [Seen::Ended]);
    }
}

#[test]
fn beep_checks_the_count_when_yielded_and_caps_repetitions() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  for (const times of [0, -1, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1]) {
    const beep = Script.beep(times);
    try {
      yield* beep;
      throw new Error(`accepted ${times} beeps`);
    } catch (error) {
      if (!(error instanceof RangeError) || !error.message.includes("beep")) throw error;
    }
  }
  yield* Script.beep();
  yield* Script.beep(3);
  yield* Script.beep(16);
  yield* Script.beep(1_000_000);
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [1, 3, 16, 16].map(|times| Request::Script(SC::Beep {
            times: times.try_into().unwrap()
        }))
    );
}

#[test]
fn schemas_parse_values_and_fail_with_every_problem() {
    let finished = run(&[(
        "main.ts",
        r#"import * as S from "mira/schema";

const Farm = S.object({
  map: S.string().min(1),
  kills: S.number().int().min(1).default(10),
  mode: S.literal("solo", "party"),
  drops: S.array(S.string()).optional(),
});

export default function* () {
  const farm = yield* Farm.parse({ map: "battleunderb", mode: "solo", extra: true });
  console.log(JSON.stringify(farm));
  console.log(`${Farm.is(farm)} ${Farm.is({ map: "" })}`);
  try {
    yield* Farm.parse({ map: "", kills: 2.5, mode: "raid", drops: ["Bone", 3] });
  } catch (error) {
    if (!(error instanceof S.ParseError)) throw error;
    console.log(`${error._tag} ${JSON.stringify(error.issues.map((issue) => issue.path))}`);
  }
  yield* S.object({ quests: S.array(S.object({ id: S.number() })) }).parse({ quests: [{ id: "7" }] });
}
"#,
    )]);
    assert_eq!(
        finished.logs,
        [
            r#"{"map":"battleunderb","kills":10,"mode":"solo"}"#,
            "true false",
            r#"ParseError [["map"],["kills"],["mode"],["drops",1]]"#,
        ]
    );
    assert_eq!(
        failure(&finished.outcome).0,
        r#"quests[0].id: Expected number, got "7""#
    );
}

#[test]
fn environment_requests_reach_the_player_typed() {
    use crate::{automation::quests::Registered, domain::inventory::ItemQuery};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Drops, Player, Quests } from "mira";

export default function* () {
  yield* Quests.register([4432, { questId: 4433, rewardItemId: 50 }]);
  yield* Quests.unregister([4432]);
  yield* Quests.unregisterAll();
  yield* Quests.getRegistered();
  yield* Quests.getConfig();
  yield* Quests.configure({ acceptRewards: true }, {});
  yield* Drops.register(["Gem", { itemId: 5 }], { temporary: false });
  yield* Drops.unregister(["Gem"]);
  yield* Drops.unregisterAll();
  yield* Drops.getRegistered();
  yield* Drops.getConfig();
  yield* Drops.configure({ acceptAc: true, rejectOthers: true });
  yield* Player.boosts.isActive("xp");
  yield* Player.boosts.register(["XP Boost"]);
  yield* Player.boosts.unregister(["XP Boost"]);
  yield* Player.boosts.unregisterAll();
  yield* Player.boosts.getRegistered();
  yield* Player.boosts.getConfig();
  yield* Player.boosts.configure({ enabled: false }, { temporary: false });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let gem = || ItemQuery::Name("Gem".into());
    let boost = || vec![ItemQuery::Name("XP Boost".into())];
    assert_eq!(
        requests,
        [
            Request::QuestRegistry(QR::Register {
                temporary: false,
                quests: vec![
                    Registered {
                        quest_id: 4432,
                        reward_item_id: None,
                    },
                    Registered {
                        quest_id: 4433,
                        reward_item_id: Some(50),
                    },
                ],
            }),
            Request::QuestRegistry(QR::Unregister {
                quest_ids: vec![4432],
            }),
            Request::QuestRegistry(QR::UnregisterAll),
            Request::QuestRegistry(QR::Registered),
            Request::QuestRegistry(QR::Config),
            Request::QuestRegistry(QR::Configure(Change {
                temporary: false,
                patch: QuestPatch {
                    accept_rewards: Some(true),
                    ..Default::default()
                }
            })),
            Request::DropRegistry(DR::Register {
                temporary: false,
                items: vec![gem(), ItemQuery::ItemId { item_id: 5 }],
            }),
            Request::DropRegistry(DR::Unregister { items: vec![gem()] }),
            Request::DropRegistry(DR::UnregisterAll),
            Request::DropRegistry(DR::Registered),
            Request::DropRegistry(DR::Config),
            Request::DropRegistry(DR::Configure(Change {
                temporary: false,
                patch: DropPatch {
                    accept_ac: Some(true),
                    reject_others: Some(true),
                    ..Default::default()
                }
            })),
            Request::Player(P::HasBoost {
                kind: crate::domain::player::Boost::Xp,
            }),
            Request::BoostRegistry(BR::Register {
                items: boost(),
                temporary: false
            }),
            Request::BoostRegistry(BR::Unregister { items: boost() }),
            Request::BoostRegistry(BR::UnregisterAll),
            Request::BoostRegistry(BR::Registered),
            Request::BoostRegistry(BR::Config),
            Request::BoostRegistry(BR::Configure(Change {
                temporary: false,
                patch: BoostPatch {
                    enabled: Some(false),
                }
            })),
        ]
    );
}

#[test]
fn world_requests_reach_the_player_typed() {
    use crate::domain::world::{MonMapId, MonsterQuery};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { World } from "mira";

export default function* () {
  yield* World.getAreaId();
  yield* World.getRoomNumber();
  yield* World.getCells();
  yield* World.getCellPads();
  yield* World.getMonsters({ cell: "r2" });
  yield* World.getMonster("Frogzard");
  yield* World.isMonsterAvailable({ monMapId: 5 });
  yield* World.getMonsterDrops({ monMapId: 5 });
  yield* World.setSpawnPoint({ pad: "Left" });
  yield* World.getMapItem(3);
  yield* World.loadSwf("town.swf");
  yield* World.reload();
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let five = || MonsterQuery::MonMapId {
        mon_map_id: MonMapId(5),
    };
    assert_eq!(
        requests,
        [
            W::AreaId,
            W::RoomNumber,
            W::Cells,
            W::CellPads,
            W::Monsters {
                cell: Some("r2".into())
            },
            W::Monster {
                query: MonsterQuery::Name("Frogzard".into())
            },
            W::MonsterAvailable { query: five() },
            W::MonsterDrops { query: five() },
            W::SetSpawnPoint {
                cell: None,
                pad: Some("Left".into())
            },
            W::MapItem { item_id: 3 },
            W::LoadSwf {
                swf: "town.swf".into()
            },
            W::Reload,
        ]
        .map(Request::World)
    );
}

#[test]
fn flash_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Flash } from "mira";

export default function* () {
  const hp = yield* Flash.get<number>("world.myAvatar.dataLeaf.intHP");
  console.log(`hp ${hp}`);
  yield* Flash.getStatic("loginInfo.strUsername");
  yield* Flash.isNull("world.myAvatar.pMC");
  yield* Flash.set("world.questTree", {});
  yield* Flash.call("world.moveToCell", "Enter", "Spawn");
  yield* Flash.call("world.rest");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Flash(FL::Get { .. }) => json!(2500),
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["hp 2500"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            FL::Get {
                path: "world.myAvatar.dataLeaf.intHP".into()
            },
            FL::GetStatic {
                path: "loginInfo.strUsername".into()
            },
            FL::IsNull {
                path: "world.myAvatar.pMC".into()
            },
            FL::Set {
                path: "world.questTree".into(),
                value: json!({})
            },
            FL::Call {
                path: "world.moveToCell".into(),
                args: vec![json!("Enter"), json!("Spawn")]
            },
            FL::Call {
                path: "world.rest".into(),
                args: vec![]
            },
        ]
        .map(Request::Flash)
    );
}

#[test]
fn invalid_queries_fail_the_call_instead_of_acting_on_something_else() {
    for call in [
        "Shops.buy({ shopItemId: 1.5, itemId: 11482 })",
        "Combat.useSkill(1, { target: null })",
        "Combat.useSkill(1, { target: Combat.getTarget })",
    ] {
        let source = format!(
            r#"import {{ Combat, Shops }} from "mira";

export default function* () {{
  yield* {call};
}}
"#
        );
        let folder = Folder::new(&[("main.js", &source)]);
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            "main.js",
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(true)))),
        )
        .finish();
        let (message, stack) = failure(&finished.outcome);
        assert!(message.contains("Mira can't send"), "{call}: {message}");
        assert!(stack.contains("main.js:4"), "{call}: {stack}");
        assert_eq!(player.seen(), [Seen::Ended], "{call}");
    }
}

#[test]
fn invalid_action_numbers_never_reach_the_player() {
    assert_script_requests(
        r#"import { Bank, Combat, Drops, House, Inventory, Items, Player, Quests, Shops, TempInventory } from "mira";

export default function* () {
  const quantities = [
    null, NaN, Infinity, -Infinity, 1.5, 2 ** 31, -2147483649,
    { toJSON: () => null }, { toJSON: () => undefined },
  ];
  const invalid = [
    ...quantities.map(quantity => Shops.sell("Gem", { quantity })),
    Shops.buy("Gem", { quantity: null }),
    Shops.canBuy("Gem", { quantity: null }),
    Shops.isOpen(null),
    Shops.close(null),
    Inventory.contains({ name: "Gem", quantity: 3 }, null),
    TempInventory.contains("Gem", null),
    Bank.contains("Gem", null),
    House.contains("Gem", null),
    Drops.contains("Gem", null),
    Items.contains("Gem", null),
    Items.ensure("Gem", null),
    Combat.farm("*", { name: "Gem", quantity: null }),
    Player.walkTo(42, 5, { speed: null }),
    Quests.complete(7, { rewardItemId: null }),
  ];
  for (const [index, action] of invalid.entries()) {
    try {
      yield* action;
    } catch (error) {
      if (error instanceof Error && error.stack.includes("main.ts") && !error.message.includes("Gem")) continue;
      throw error;
    }
    throw new Error(`accepted invalid action ${index}`);
  }
  yield* Shops.sell("Gem", { quantity: undefined });
  Object.prototype.toJSON = () => ({ domain: "shops", op: "sell", query: "Gem" });
  try {
    yield* Shops.sell({ itemId: 7 }, { quantity: 2 });
  } finally {
    delete Object.prototype.toJSON;
  }
}
"#,
        json!([
            { "domain": "shops", "op": "sell", "query": "Gem" },
            { "domain": "shops", "op": "sell", "query": { "itemId": 7 }, "quantity": 2 }
        ]),
    );
}

#[test]
fn invalid_json_values_never_reach_the_player() {
    assert_script_requests(
        r#"import { Army, Flash, Packets } from "mira";

export default function* () {
  let hooks = 0;
  const hook = { toJSON() { hooks++; return NaN; } };
  const invalid = [
    NaN, Infinity, -Infinity, { nested: [NaN] }, hook, [hook],
    undefined, [undefined], JSON.rawJSON("1e400"),
  ];
  for (const value of invalid) {
    for (const action of [
      Flash.set("world.data", value),
      Flash.call("world.update", "name", value),
      Army.gather("items", value),
      Packets.sendToClient({ cmd: "items", rows: [value] }),
    ]) {
      try {
        yield* action;
      } catch (error) {
        if (error instanceof Error && error.stack.includes("main.ts") &&
            /value|args|data/.test(error.message)) continue;
        throw error;
      }
      throw new Error("accepted an invalid JSON value");
    }
  }
  if (hooks !== 0) throw new Error("ran a serialization hook");
  yield* Flash.set("world.data", null);
  let reads = 0;
  const row = { get n() { return ++reads === 1 ? JSON.rawJSON("9007199254740993") : NaN; } };
  yield* Flash.call("world.update", [false, 0], row, row);
  yield* Army.gather("items", { values: [null, "ok"] });
}
"#,
        json!([
            { "domain": "flash", "op": "set", "path": "world.data", "value": null },
            { "domain": "flash", "op": "call", "path": "world.update",
              "args": [[false, 0], { "n": 9007199254740993_u64 }, { "n": 9007199254740993_u64 }] },
            { "domain": "army", "op": "gather", "label": "items", "value": { "values": [null, "ok"] } }
        ]),
    );
}

#[test]
fn numbers_that_are_not_finite_throw_range_errors_when_yielded_before_any_player_call() {
    let folder = Folder::new(&[(
        "main.js",
        r#"import { AutoRelogin, Combat, Events, Inventory, Quests, Script, Settings, Shops } from "mira";

const profile = (step) => ({ profile: { onCooldown: "wait", steps: [{ skill: 1, ...step }] } });
const calls = {
  quantity: (number) => Inventory.contains("Gem", number),
  itemId: (number) => Inventory.equip({ itemId: number }),
  shopItemId: (number) => Shops.getItem({ shopItemId: number }),
  monMapId: (number) => Combat.kill("*", { targetPriority: [{ monMapId: number }] }),
  questIds: (number) => Quests.acceptBatch([13, number]),
  rewardItemId: (number) => Quests.register([{ questId: 13, rewardItemId: number }]),
  room: (number) => Script.options.update({ rooms: { kind: "private", room: number } }),
  minutes: (number) => Script.options.update({ stalled: { minutes: number } }),
  walkSpeed: (number) => Settings.update({ walkSpeed: number }),
  delaySeconds: (number) => AutoRelogin.update({ delaySeconds: number }),
  skills: (number) => Combat.kill("*", { skills: [1, number] }),
  targetId: (number) => Events.subscribe({ type: "auraAdded", targetId: number }),
  atMost: (number) => Combat.kill("*", profile({ when: [{ type: "mp", atMost: number }] })),
};

export default function* () {
  for (const [field, call] of Object.entries(calls)) {
    for (const number of [NaN, Infinity, -Infinity]) {
      const action = call(number);
      try {
        yield* action;
      } catch (error) {
        const named = error instanceof RangeError && error.message.includes(field);
        if (named && error.stack.includes("main.js")) continue;
        throw error;
      }
      throw new Error(`accepted ${number} as ${field}`);
    }
  }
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
fn invalid_durations_throw_range_errors_when_yielded_before_any_player_call() {
    let folder = Folder::new(&[(
        "main.js",
        r#"import { Army, Combat, Player, Script, Wait } from "mira";
import * as Http from "mira/http";

const steps = (step) => ({ onCooldown: "wait", steps: [{ skill: 1, ...step }] });
const priority = (step) => ({ onCooldown: "wait", priority: [{ skill: 1, ...step }], steps: [] });
const never = () => { throw new Error("the condition ran"); };
const work = { done: Player.isReady, work: Player.rest };
const intervals = [
  ["skillInterval", (skillInterval) => Combat.kill("*", { skillInterval })],
  ["skillInterval", (skillInterval) => Combat.farm("*", "Gem", { skillInterval })],
  ["pauseAfter", (pauseAfter) => Combat.kill("*", { profile: steps({ pauseAfter }) })],
  ["pauseAfter", (pauseAfter) => Combat.farm("*", "Gem", { profile: priority({ pauseAfter }) })],
];
const timeouts = [
  ["timeout", (timeout) => Army.start("ultras", { timeout })],
  ["timeout", (timeout) => Army.sync("ready", { timeout })],
  ["timeout", (timeout) => Army.gather("count", 1, { timeout })],
  ["timeout", (timeout) => Army.joinMap("bossmap", { timeout })],
  ["timeout", (timeout) => Army.until("ready", work, { timeout })],
  ["timeout", (timeout) => Army.equipSet("boss", { timeout })],
  ["timeout", (timeout) => Army.loopTaunt([], { timeout })],
  ["timeout", (timeout) => Http.request("https://example.com", { timeout })],
];
const waits = [
  ["duration", (duration) => Script.sleep(duration)],
  ["interval", (interval) => Wait.until(never, { interval })],
  ["timeout", (timeout) => Wait.until(never, { timeout })],
  ["timeout", (timeout) => Wait.forPacket({ cmd: "ct" }, { timeout, trigger: never })],
  ["timeout", (timeout) => Wait.forEvent({ type: "mapJoined" }, { timeout, trigger: never })],
  ["interval", (interval) => Army.until("ready", work, { interval })],
];
const malformed = [
  NaN, "", ".5 seconds", "1e3 millis", "+5 seconds", "500ms", "NaN millis",
  [0, -1_000_000_000], null, 5n, Symbol(),
];
const outOfRange = [
  -100, -0.5, -Infinity, "-1 second", "-0.0000001 millis", "-Infinity",
  "Infinity", "9".repeat(308) + " weeks",
];

export default function* () {
  function* reject(calls, durations) {
    for (const [field, call] of calls) {
      for (const duration of durations) {
        const action = call(duration);
        try {
          yield* action;
        } catch (error) {
          const invalid = error instanceof RangeError || error.reason === "invalidRequest";
          if (invalid && error.message.includes(`${field} must be`)) continue;
          throw error;
        }
        throw new Error(`accepted ${String(duration)} as ${field}`);
      }
    }
  }
  yield* reject([...intervals, ...timeouts, ...waits], malformed);
  yield* reject([...intervals, ...timeouts], outOfRange);
  yield* reject(intervals, [Infinity]);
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
fn waits_treat_a_past_deadline_as_no_wait_and_infinity_as_no_limit() {
    use scripting::{army::Request as AY, feeds::Request as F};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Army, Script, Wait, type Duration } from "mira";

const no = () => Effect.succeed(false);
const third = () => {
  let checks = 0;
  return () => Effect.sync(() => ++checks === 3);
};

export default function* () {
  const past: Duration[] = [0, -5000, -Infinity, "0 millis", "-1 minute"];
  for (const wait of past) {
    yield* Script.sleep(wait);
    const met = yield* Wait.until(third(), { interval: wait });
    const late = yield* Wait.until(no, { interval: "1 hour", timeout: wait });
    const packet = yield* Wait.forPacket({ cmd: "ct" }, { timeout: wait });
    const event = yield* Wait.forEvent({ type: "mapJoined" }, { timeout: wait });
    yield* Army.until("ready", { done: no, work: no }, { interval: wait });
    console.log(met, late, packet, event);
  }
  for (const forever of [Infinity, "Infinity"] as Duration[]) {
    console.log(yield* Wait.until(third(), { interval: "1 millis", timeout: forever }));
    const endless = [
      Script.sleep(forever),
      Wait.until(third(), { interval: forever }),
      Wait.forPacket({ cmd: "ct" }, { timeout: forever }),
      Wait.forEvent({ type: "mapJoined" }, { timeout: forever }),
    ];
    for (const wait of endless) {
      const ended = yield* Effect.raceFirst(
        Effect.as(wait, "ended"),
        Effect.as(Script.sleep(20), "waiting"),
      );
      console.log(ended);
    }
  }
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => None,
            Request::Army(AY::Until { .. }) => Some(Ok(json!(false))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let forever = ["true", "waiting", "waiting", "waiting", "waiting"];
    let expected = [["true false null null"; 5], forever, forever].concat();
    assert_eq!(finished.logs, expected);
}

#[test]
fn combat_player_and_aura_requests_reach_the_player_typed() {
    use crate::domain::{
        inventory::ItemQuery,
        profiles::ProfileChoice,
        world::{MonMapId, MonsterQuery},
    };
    use scripting::combat::Farm;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Combat, Player, Players } from "mira";

export default function* () {
  yield* Combat.getTarget();
  yield* Combat.hasTarget();
  yield* Combat.attack("Frogzard");
  yield* Combat.useSkill(2, { target: { monMapId: 5 }, waitUntilReady: true });
  yield* Combat.canUseSkill(0);
  yield* Combat.getSkillCooldown(5);
  yield* Combat.cancelTarget();
  yield* Combat.cancelAutoAttack();
  yield* Combat.exit();
  yield* Combat.kill("*");
  yield* Combat.kill("Boss", { skills: [3, 1, 5], targetPriority: [{ monMapId: 1 }, "Orb"] });
  yield* Combat.kill("Boss", { skillInterval: "1.5 seconds" });
  yield* Combat.kill("Boss", { profile: "Boss healer" });
  yield* Combat.kill("Boss", {
    skillInterval: 1e20,
    profile: {
      onCooldown: "wait",
      triggers: [{ includes: "prepares", skill: 3 }],
      priority: [{ skill: 2, pauseAfter: "0.5 seconds" }],
      steps: [{ skill: 1, when: [{ type: "hp", of: "anyAlly", atMost: "60%" }] }, { skill: 4, pauseAfter: 1e20 }],
    },
  });
  yield* Combat.hunt("Frogzard");
  yield* Combat.hunt({ monMapId: 4 }, { preferMostMatches: true });
  yield* Combat.farm("Frogzard", "Frogzard Tooth");
  yield* Combat.farm("Frogzard", { name: "Frogzard Tooth", quantity: 5 }, { preferMostMatches: true });
  yield* Combat.farm({ monMapId: 3 }, { itemId: 12, name: "Gem", quantity: 2 }, {
    stayInCell: true,
    profile: "Boss healer",
  });
  yield* Player.getAuras();
  yield* Player.getAura("Spirit Power");
  yield* Player.hasAura("Spirit Power");
  yield* Player.goToPlayer("player2");
  yield* Players.getAll();
  yield* Players.get("player1");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let skill = |slot: u8| serde_json::from_value(json!(slot)).unwrap();
    let mut expected: Vec<Request> = [
        C::Target,
        C::HasTarget,
        C::Attack {
            query: MonsterQuery::Name("Frogzard".into()),
        },
        C::UseSkill {
            skill: skill(2),
            target: Some(MonsterQuery::MonMapId { mon_map_id: MonMapId(5) }),
            force: None,
            wait_until_ready: Some(true),
        },
        C::CanUseSkill { skill: skill(0) },
        C::SkillCooldown { skill: skill(5) },
        C::CancelTarget,
        C::CancelAutoAttack,
        C::Exit,
        C::Kill {
            query: MonsterQuery::Name("*".into()),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: Some(vec![skill(3), skill(1), skill(5)]),
            skill_interval_ms: None,
            target_priority: Some(vec![
                MonsterQuery::MonMapId { mon_map_id: MonMapId(1) },
                MonsterQuery::Name("Orb".into()),
            ]),
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: Some(1500.into()),
            target_priority: None,
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: Some(ProfileChoice::Named("Boss healer".into())),
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: Some(MAX_SAFE_INTEGER.into()),
            target_priority: None,
            profile: Some(ProfileChoice::Inline(
                serde_json::from_value(serde_json::json!({
                    "onCooldown": "wait",
                    "triggers": [{ "includes": "prepares", "skill": 3 }],
                    "priority": [{ "skill": 2, "pauseAfter": 500 }],
                    "steps": [
                        { "skill": 1, "when": [{ "type": "hp", "of": "anyAlly", "atMost": "60%" }] },
                        { "skill": 4, "pauseAfter": MAX_SAFE_INTEGER }
                    ]
                }))
                .unwrap(),
            )),
        },
        C::Hunt {
            query: MonsterQuery::Name("Frogzard".into()),
            prefer_most_matches: None,
        },
        C::Hunt {
            query: MonsterQuery::MonMapId { mon_map_id: MonMapId(4) },
            prefer_most_matches: Some(true),
        },
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::Name("Frogzard".into()),
            item: ItemQuery::Name("Frogzard Tooth".into()),
            quantity: Some(1.into()),
            stay_in_cell: None,
            prefer_most_matches: None,
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        })),
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::Name("Frogzard".into()),
            item: ItemQuery::Name("Frogzard Tooth".into()),
            quantity: Some(5.into()),
            stay_in_cell: None,
            prefer_most_matches: Some(true),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        })),
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::MonMapId { mon_map_id: MonMapId(3) },
            item: ItemQuery::ItemId { item_id: 12 },
            quantity: Some(2.into()),
            stay_in_cell: Some(true),
            prefer_most_matches: None,
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: Some(ProfileChoice::Named("Boss healer".into())),
        })),
    ]
    .map(Request::Combat)
    .into();
    expected.extend(
        [
            P::Auras,
            P::Aura {
                name: "Spirit Power".into(),
            },
            P::HasAura {
                name: "Spirit Power".into(),
            },
            P::GoToPlayer {
                username: "player2".into(),
            },
        ]
        .map(Request::Player),
    );
    expected.extend([
        Request::Players(PL::All),
        Request::Players(PL::Get {
            username: "player1".into(),
        }),
    ]);
    assert_eq!(requests, expected);
}

#[test]
fn invalid_ids_and_counts_never_reach_the_player() {
    let folder = Folder::new(&[
        (
            "count.ts",
            "import { Bank } from \"mira\";\nexport default function* () { yield* Bank.contains(\"Gem\", 2.5); }\n",
        ),
        (
            "id.ts",
            "import { House } from \"mira\";\nexport default function* () { yield* House.getItem({ itemId: 3.5 }); }\n",
        ),
        (
            "faction.ts",
            "import { Player } from \"mira\";\nexport default function* () { yield* Player.factions.get(20); }\n",
        ),
        (
            "faction-id.ts",
            "import { Player } from \"mira\";\nexport default function* () { yield* Player.factions.get({ factionId: 3.5 }); }\n",
        ),
    ]);
    for entry in ["count.ts", "id.ts", "faction.ts", "faction-id.ts"] {
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            entry,
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(null)))),
        )
        .finish();
        assert!(
            matches!(finished.outcome, Outcome::Failed { .. }),
            "{entry}: {:?}",
            finished.outcome
        );
        assert!(
            !player
                .seen()
                .iter()
                .any(|seen| matches!(seen, Seen::Call(..))),
            "{entry}"
        );
    }
}

#[test]
fn item_requests_reach_the_player_typed() {
    use crate::domain::{
        enhancements::Slot,
        inventory::{ItemQuery, Pool},
        shops::ShopItemQuery,
    };

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Bank, Drops, House, Inventory, Items, Shops, TempInventory } from "mira";

export default function* () {
  const requirement = { itemId: 3, name: "Gem", quantity: 50 };
  yield* Inventory.getItems();
  yield* Inventory.getItem("Potion");
  yield* Inventory.getQuantity({ itemId: 7 });
  yield* Inventory.contains("Potion");
  yield* Inventory.contains("Potion", 5);
  yield* Inventory.contains(requirement);
  yield* Inventory.isEquipped("Helm");
  yield* Inventory.getSlots();
  yield* Inventory.getUsedSlots();
  yield* Inventory.getAvailableSlots("misc");
  yield* Inventory.equip("Armor");
  yield* Inventory.equip("Armor", { wear: true });
  yield* Inventory.equipByEnhancement({ enhancement: "forge", slot: "helm" }, { wear: true });
  yield* Inventory.unequip("Helm");
  yield* Inventory.wear({ itemId: 8 });
  yield* Inventory.use("Tonic");
  yield* TempInventory.getItems();
  yield* TempInventory.getItem("Scale");
  yield* TempInventory.getQuantity("Scale");
  yield* TempInventory.contains({ name: "Scale", quantity: 10 });
  yield* Bank.load();
  yield* Bank.getItems();
  yield* Bank.getItem("Gem");
  yield* Bank.getQuantity({ itemId: 3 });
  yield* Bank.contains({ itemId: 3, quantity: 2 });
  yield* Bank.getSlots();
  yield* Bank.getUsedSlots();
  yield* Bank.getAvailableSlots();
  yield* Bank.isOpen();
  yield* Bank.open();
  yield* Bank.deposit("Gem");
  yield* Bank.withdraw({ itemId: 3 });
  yield* Bank.swap("Gem", "Ore");
  yield* Bank.depositBatch(["Gem", { itemId: 3 }]);
  yield* Bank.withdrawBatch(["Ore"]);
  yield* House.getItems();
  yield* House.getItem("Chair");
  yield* House.getQuantity({ itemId: 4 });
  yield* House.contains({ name: "Chair", quantity: 2 });
  yield* House.getSlots();
  yield* House.getUsedSlots();
  yield* House.getAvailableSlots();
  yield* Items.contains("Gem");
  yield* Items.contains({ itemId: 3 }, 2);
  yield* Items.contains(requirement);
  yield* Items.contains(requirement, 1);
  yield* Items.ensure(requirement);
  yield* Items.ensure("Scale", 10);
  yield* Drops.getItems();
  yield* Drops.getItem({ itemId: 45230 });
  yield* Drops.contains({ name: "Gem", quantity: 2 });
  yield* Drops.accept("Gem");
  yield* Drops.reject({ itemId: 45230 });
  yield* Shops.load(2114);
  yield* Shops.getCurrent();
  yield* Shops.getItems();
  yield* Shops.getItem({ shopItemId: 9740 });
  yield* Shops.isOpen();
  yield* Shops.close(2114);
  yield* Shops.canBuy("Gem", { quantity: 10 });
  yield* Shops.getMaxBuyQuantity({ itemId: 11482 });
  yield* Shops.buy({ shopItemId: 9740 });
  yield* Shops.sell("Gem");
  yield* Shops.sell({ itemId: 3 }, { quantity: 2 });
  yield* Shops.enhanceItem("Sword", { enhancement: "lucky", special: "spiral carve" });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let name = |name: &str| ItemQuery::Name(name.into());
    let id = |item_id: i32| ItemQuery::ItemId { item_id };
    let mut expected: Vec<Request> = [
        I::Items,
        I::Item {
            query: name("Potion"),
        },
        I::Quantity { query: id(7) },
        I::Contains {
            query: name("Potion"),
            quantity: None,
        },
        I::Contains {
            query: name("Potion"),
            quantity: Some(5.into()),
        },
        I::Contains {
            query: id(3),
            quantity: Some(50.into()),
        },
        I::Equipped {
            query: name("Helm"),
        },
        I::Slots,
        I::UsedSlots {
            pool: Some(Pool::Bag),
        },
        I::AvailableSlots {
            pool: Some(Pool::Misc),
        },
        I::Equip {
            query: name("Armor"),
            wear: None,
        },
        I::Equip {
            query: name("Armor"),
            wear: Some(true),
        },
        I::EquipByEnhancement {
            enhancement: "forge".into(),
            special: None,
            slot: Some(Slot::Helm),
            wear: Some(true),
        },
        I::Unequip {
            query: name("Helm"),
        },
        I::Wear { query: id(8) },
        I::Use {
            query: name("Tonic"),
        },
    ]
    .map(Request::Inventory)
    .to_vec();
    expected.extend(
        [
            T::Items,
            T::Item {
                query: name("Scale"),
            },
            T::Quantity {
                query: name("Scale"),
            },
            T::Contains {
                query: name("Scale"),
                quantity: Some(10.into()),
            },
        ]
        .map(Request::TempInventory),
    );
    expected.extend(
        [
            B::Load,
            B::Items,
            B::Item { query: name("Gem") },
            B::Quantity { query: id(3) },
            B::Contains {
                query: id(3),
                quantity: Some(2.into()),
            },
            B::Slots,
            B::UsedSlots,
            B::AvailableSlots,
            B::IsOpen,
            B::Open,
            B::Deposit { query: name("Gem") },
            B::Withdraw { query: id(3) },
            B::Swap {
                inventory_query: name("Gem"),
                bank_query: name("Ore"),
            },
            B::Deposit { query: name("Gem") },
            B::Deposit { query: id(3) },
            B::Withdraw { query: name("Ore") },
        ]
        .map(Request::Bank),
    );
    expected.extend(
        [
            H::Items,
            H::Item {
                query: name("Chair"),
            },
            H::Quantity { query: id(4) },
            H::Contains {
                query: name("Chair"),
                quantity: Some(2.into()),
            },
            H::Slots,
            H::UsedSlots,
            H::AvailableSlots,
        ]
        .map(Request::House),
    );
    expected.extend(
        [
            IT::Contains {
                query: name("Gem"),
                quantity: None,
            },
            IT::Contains {
                query: id(3),
                quantity: Some(2.into()),
            },
            IT::Contains {
                query: id(3),
                quantity: Some(50.into()),
            },
            IT::Contains {
                query: id(3),
                quantity: Some(1.into()),
            },
            IT::Ensure {
                query: id(3),
                quantity: Some(50.into()),
            },
            IT::Ensure {
                query: name("Scale"),
                quantity: Some(10.into()),
            },
        ]
        .map(Request::Items),
    );
    expected.extend(
        [
            D::Items,
            D::Item { query: id(45230) },
            D::Contains {
                query: Some(name("Gem")),
                quantity: Some(2.into()),
            },
            D::Accept { query: name("Gem") },
            D::Reject { query: id(45230) },
        ]
        .map(Request::Drops),
    );
    let listing = ShopItemQuery::ShopItemId { shop_item_id: 9740 };
    expected.extend(
        [
            S::Load { shop_id: 2114 },
            S::Current,
            S::Items,
            S::Item {
                query: listing.clone(),
            },
            S::IsOpen { shop_id: None },
            S::Close {
                shop_id: Some(2114),
            },
            S::CanBuy {
                query: ShopItemQuery::Item(name("Gem")),
                quantity: Some(10),
            },
            S::MaxBuyQuantity {
                query: ShopItemQuery::Item(id(11482)),
            },
            S::Buy {
                query: listing,
                quantity: None,
            },
            S::Sell {
                query: name("Gem"),
                quantity: None,
            },
            S::Sell {
                query: id(3),
                quantity: Some(2),
            },
            S::EnhanceItem {
                query: name("Sword"),
                enhancement: "lucky".into(),
                special: Some("spiral carve".into()),
            },
        ]
        .map(Request::Shops),
    );
    assert_eq!(requests, expected);
}

#[tokio::test]
async fn nonpositive_item_quantities_never_call_the_game() {
    use crate::domain::{CombatCooldown, counter_attack::CounterAttacks, profiles::ProfileLibrary};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Bank, Combat, Drops, House, Inventory, Items, Shops, TempInventory } from "mira";

export default function* () {
  for (const quantity of [0, -1]) {
    const item = { name: "Gem", quantity };
    console.log(
      yield* Inventory.contains("Gem", quantity),
      yield* TempInventory.contains(item),
      yield* Bank.contains(item),
      yield* House.contains(item),
      yield* Items.contains({ name: "Gem", quantity: 5 }, quantity),
      yield* Drops.contains(item),
      yield* Items.ensure("Gem", quantity),
      yield* Combat.farm("Frogzard", item),
      yield* Shops.sell("Gem", { quantity }),
    );
  }
}
"#,
    )]);
    let (send, messages) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            let _ = send.send(message);
        }),
    );
    let loader = FakeLoader::new(|callback, _| panic!("unexpected call {callback}"));
    let events = Events::default();
    let cooldown = CombatCooldown::default();
    let counters = CounterAttacks::default();
    let (_, profiles) = tokio::sync::watch::channel(Arc::new(ProfileLibrary::default()));
    while let ToPlayer::Call(call) = messages.recv_timeout(Duration::from_secs(5)).unwrap() {
        let subscribe = |wants| events.subscribe(wants);
        let reply = match call.request {
            Request::Inventory(request) => {
                scripting::inventory::serve(&loader, subscribe, &cooldown, request).await
            }
            Request::TempInventory(request) => scripting::inventory::serve_temp(&loader, request),
            Request::Bank(request) => scripting::bank::serve(&loader, subscribe, request).await,
            Request::House(request) => scripting::house::serve(&loader, request),
            Request::Items(request) => scripting::items::serve(&loader, subscribe, request).await,
            Request::Drops(request) => scripting::drops::serve(&loader, subscribe, request).await,
            Request::Shops(request) => {
                scripting::shops::serve(&loader, subscribe, Rooms::default(), request).await
            }
            Request::Combat(request) => {
                scripting::combat::serve(&loader, subscribe, (&counters).into(), &profiles, request)
                    .await
            }
            other => panic!("unexpected request {other:?}"),
        };
        call.reply.send(reply);
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["true true true true true true true true false"; 2]
    );
}

#[test]
fn ensure_warns_when_a_banked_stack_cant_be_withdrawn() {
    use crate::domain::inventory::ItemQuery;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Items } from "mira";

export default function* () {
  console.log(`${yield* Items.ensure("Gem")}`);
  console.log(`${yield* Items.ensure({ itemId: 3 }, 2)}`);
  console.log(`${yield* Items.ensure("Ore")}`);
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Items(IT::Ensure { query, .. }) => Some(Ok(match query {
                ItemQuery::Name(name) if name.as_str() == "Ore" => json!("missing"),
                ItemQuery::Name(_) => json!("held"),
                ItemQuery::ItemId { .. } => json!("stuck"),
            })),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "true",
            "warn: Item 3 is in the bank, but it couldn't be withdrawn. Check that there's room for it.",
            "false",
            "false",
        ]
    );
}

#[test]
fn installed_scripts_can_still_load_a_single_quest() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Quests } from "mira";

export default function* () {
  const loaded = yield* Quests.load(802, { silent: true });
  const missing = yield* Quests.load(3075);
  console.log(loaded === true, missing === false);
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| {
            let Request::Quests(Q::LoadBatch { quest_ids, silent }) = request else {
                panic!("unexpected {request:?}");
            };
            Some(Ok(match (quest_ids.as_slice(), silent) {
                ([802], Some(true)) => json!([true]),
                ([3075], None) => json!([false]),
                _ => panic!("unexpected {request:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true true"]);
}

#[test]
fn quest_requests_reach_the_player_typed() {
    use crate::domain::quests::TurnIns;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Quests } from "mira";

export default function* () {
  const quest = yield* Quests.get(6552);
  const missing = yield* Quests.get(6553, { silent: false });
  console.log(`${quest?.status} ${missing === null}`);
  yield* Quests.loadBatch([8152, 8153], { silent: true });
  yield* Quests.getAccepted();
  yield* Quests.isInProgress(6552);
  yield* Quests.isAvailable(6552);
  yield* Quests.canComplete(6552);
  yield* Quests.getMaxTurnIns(6552);
  yield* Quests.accept(6552);
  yield* Quests.accept(6553, { silent: true });
  yield* Quests.acceptBatch([8152, 8153]);
  yield* Quests.complete(6552);
  yield* Quests.complete(6552, { turnIns: 3, rewardItemId: 45230 });
  yield* Quests.complete(6552, { rewardItemId: 45230 });
  yield* Quests.abandon(6552);
  const done = yield* Quests.hasCompleted(6552);
  const onCooldown = yield* Quests.isOnCooldown(6552, { silent: true });
  console.log(`${done} ${onCooldown} ${yield* Quests.hasCompleted(6553)}`);
  yield* Quests.fakeComplete(6552, { silent: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Quests(Q::Get { quest_id: 6552, .. }) => {
                    json!({ "id": 6552, "status": "waitingForReset" })
                }
                Request::Quests(Q::History { quest_id: 6552, .. }) => {
                    json!({ "completed": true, "onCooldown": false })
                }
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["waitingForReset true", "true false false"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Q::Get {
                quest_id: 6552,
                silent: None,
            },
            Q::Get {
                quest_id: 6553,
                silent: Some(false),
            },
            Q::LoadBatch {
                quest_ids: vec![8152, 8153],
                silent: Some(true),
            },
            Q::Accepted,
            Q::InProgress { quest_id: 6552 },
            Q::Available { quest_id: 6552 },
            Q::CanComplete { quest_id: 6552 },
            Q::MaxTurnIns { quest_id: 6552 },
            Q::Accept {
                quest_id: 6552,
                silent: None,
            },
            Q::Accept {
                quest_id: 6553,
                silent: Some(true),
            },
            Q::AcceptBatch {
                quest_ids: vec![8152, 8153],
                silent: None,
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Maximum,
                reward_item_id: None,
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Exact(3),
                reward_item_id: Some(45230),
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Maximum,
                reward_item_id: Some(45230),
            },
            Q::Abandon { quest_id: 6552 },
            Q::History {
                quest_id: 6552,
                silent: None,
            },
            Q::History {
                quest_id: 6552,
                silent: Some(true),
            },
            Q::History {
                quest_id: 6553,
                silent: None,
            },
            Q::FakeComplete {
                quest_id: 6552,
                silent: Some(true),
            },
        ]
        .map(Request::Quests)
    );
}

fn army_info() -> serde_json::Value {
    json!({ "name": "ultras", "number": 2, "size": 2, "room": 4321, "players": ["player1", "player2"] })
}

fn army_requests(seen: Vec<Seen>) -> Vec<scripting::army::Request> {
    seen.into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Army(request)) => Some(request),
            _ => None,
        })
        .collect()
}

#[test]
fn army_requests_reach_the_player_typed() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  const army = yield* Army.start("ultras", { timeout: "2 seconds" });
  console.log(`${army?.number} of ${army?.size} in ${army?.room}`);
  yield* Army.sync("ready", { timeout: Infinity });
  yield* Army.sync("later", { timeout: 1e20 });
  console.log(JSON.stringify(yield* Army.gather("count", { kills: 2 }, { timeout: "1.5 millis" })));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Sync { .. }) => json!(null),
                Request::Army(AY::Gather { .. }) => json!([{ "kills": 1 }, { "kills": 2 }]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["2 of 2 in 4321", r#"[{"kills":1},{"kills":2}]"#]
    );
    assert_eq!(
        army_requests(player.seen()),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: Some(2000.into())
            },
            AY::Sync {
                label: "ready".into(),
                timeout_ms: None
            },
            AY::Sync {
                label: "later".into(),
                timeout_ms: Some(MAX_SAFE_INTEGER.into())
            },
            AY::Gather {
                label: "count".into(),
                value: json!({ "kills": 2 }),
                timeout_ms: Some(2.into())
            },
        ]
    );
}

#[test]
fn until_works_in_rounds_and_reports_done_until_the_army_settles() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let kills = Arc::new(AtomicUsize::new(0));
    let counted = kills.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Combat, Inventory } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.until(
    "trophy",
    {
      done: () => Inventory.contains("Trophy"),
      work: function* () {
        yield* Combat.kill("Boss");
      },
    },
    { interval: "1 millis", timeout: "1 minute" },
  );
  console.log("settled");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Until { .. }) => json!(false),
                Request::Army(AY::Settle { .. }) => return None,
                Request::Army(AY::Report { .. }) => {
                    let settle = held
                        .iter()
                        .position(|call| matches!(call.request, Request::Army(AY::Settle { .. })))
                        .expect("settle is waiting");
                    held.remove(settle).reply.send(Ok(json!(null)));
                    json!(true)
                }
                Request::Combat(C::Kill { .. }) => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    json!(true)
                }
                Request::Inventory(I::Contains { .. }) => {
                    json!(counted.load(Ordering::SeqCst) >= 2)
                }
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["settled"]);
    let seen = player.seen();
    let position = |wanted: fn(&Request) -> bool| {
        seen.iter()
            .position(|seen| matches!(seen, Seen::Call(_, request) if wanted(request)))
            .unwrap()
    };
    let until = position(|request| matches!(request, Request::Army(AY::Until { .. })));
    let first_kill = position(|request| matches!(request, Request::Combat(C::Kill { .. })));
    let report = position(|request| matches!(request, Request::Army(AY::Report { .. })));
    assert!(until < first_kill && first_kill < report, "{seen:?}");
    let kills_before_report = seen[..report]
        .iter()
        .filter(|seen| matches!(seen, Seen::Call(_, Request::Combat(C::Kill { .. }))))
        .count();
    assert_eq!(kills_before_report, 2);
    assert_eq!(
        army_requests(seen),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Until {
                label: "trophy".into(),
                done: false
            },
            AY::Settle {
                timeout_ms: Some(60_000.into())
            },
            AY::Report { done: true },
        ]
    );
}

#[test]
fn loop_taunt_sends_the_plan_asks_skip_when_on_each_turn_and_leaves_on_stop() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let checks = Arc::new(AtomicUsize::new(0));
    let hp = checks.clone();
    let release = |held: &mut Vec<Call>, wanted: fn(&Request) -> bool| {
        let position = held.iter().position(|call| wanted(&call.request))?;
        held.remove(position).reply.send(Ok(json!(null)));
        Some(())
    };
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Player } from "mira";

export default function* () {
  yield* Army.start("ultras");
  const boss = { monMapId: 3, name: "Right Boss", timestamp: 1n };
  const taunt = yield* Army.loopTaunt(
    [
      [{ target: "Left Boss", players: [1], on: "focus" }],
      [
        {
          target: boss,
          players: [2, 1],
          on: { includes: "prepares" },
          skipWhen: function* () {
            return (yield* Player.getHp()) < 50;
          },
        },
      ],
    ],
    { timeout: "5 seconds" },
  );
  yield* Army.sync("done");
  yield* taunt.stop();
  console.log("done");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            let last_turn =
                |request: &Request| matches!(request, Request::Army(AY::TauntTurn { .. }));
            let sync = |request: &Request| matches!(request, Request::Army(AY::Sync { .. }));
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::LoopTaunt { .. } | AY::TauntLeave) => json!(null),
                Request::Army(AY::TauntTurn { answered }) => {
                    match serde_json::to_value(answered.map(|answered| answered.cast)).unwrap() {
                        serde_json::Value::Null => json!({ "lease": 4, "assignment": 1 }),
                        serde_json::Value::Bool(false) => json!({ "lease": 5, "assignment": 1 }),
                        _ => {
                            let _ = release(held, sync);
                            return None;
                        }
                    }
                }
                Request::Army(AY::Sync { .. })
                    if held.iter().any(|call| last_turn(&call.request)) =>
                {
                    json!(null)
                }
                Request::Army(AY::Sync { .. }) => return None,
                Request::Player(P::Hp) => json!(if hp.fetch_add(1, Ordering::SeqCst) == 0 {
                    10
                } else {
                    90
                }),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["done"]);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    let requests = army_requests(player.seen());
    let plan = json!([
        [{ "target": "Left Boss", "players": [1], "on": { "type": "focus" }, "skips": false }],
        [{
            "target": { "monMapId": 3.0 },
            "players": [2, 1],
            "on": { "type": "message", "includes": "prepares" },
            "skips": true,
        }],
    ]);
    assert_eq!(
        requests[1],
        AY::LoopTaunt {
            plan: serde_json::from_value(plan).unwrap(),
            timeout_ms: Some(5000.into()),
        }
    );
    let answers: Vec<_> = requests
        .iter()
        .filter_map(|request| match request {
            AY::TauntTurn { answered } => Some(answered.map(|answered| answered.cast)),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [None, Some(false), Some(true)]);
    assert_eq!(requests.last(), Some(&AY::TauntLeave));
}

#[test]
fn until_skips_the_work_when_the_army_is_already_done() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Combat, Inventory } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.until("trophy", {
    done: () => Inventory.contains("Trophy"),
    work: () => Combat.kill("Boss"),
  });
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Until { .. }) => json!(true),
                Request::Inventory(I::Contains { .. }) => json!(true),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        army_requests(player.seen()),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Until {
                label: "trophy".into(),
                done: true
            },
        ]
    );
}

#[test]
fn join_map_joins_the_army_room_and_agrees_on_the_result() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  yield* Army.start("ultras");
  const destination = { map: "other", cell: "Enter", timeout: "1 second", label: "boss" } as const;
  console.log(yield* Army.joinMap("BossMap", destination));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Sync { .. }) => json!(null),
                Request::Player(P::JoinMap { .. }) => json!(true),
                Request::World(W::RoomNumber) => json!(4321),
                Request::Army(AY::Gather { .. }) => json!([true, false]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["false"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Request::Army(AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            }),
            Request::Army(AY::Sync {
                label: "joinMap bossmap".into(),
                timeout_ms: Some(1000.into())
            }),
            Request::Player(P::JoinMap {
                map: "BossMap-4321".into(),
                cell: Some("Enter".into()),
                pad: None,
                rooms: None
            }),
            Request::World(W::RoomNumber),
            Request::Army(AY::Gather {
                label: "joinMap bossmap".into(),
                value: json!(true),
                timeout_ms: Some(1000.into())
            }),
        ]
    );
}

#[test]
fn army_join_map_uses_the_base_map_for_travel_and_coordination() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  yield* Army.start("ultras");
  for (const map of ["  battleon ", "battleon-1", " battleon -old-room ", "  ", "-1"]) {
    console.log(yield* Army.joinMap(map));
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Sync { .. }) => json!(null),
                Request::Player(P::JoinMap { map, .. }) if map.as_str() == "battleon-4321" => {
                    json!(true)
                }
                Request::World(W::RoomNumber) => json!(4321),
                Request::Army(AY::Gather { value, .. }) => json!([value, value]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true", "true", "true", "false", "false"]);
    let labels: Vec<_> = army_requests(player.seen())
        .into_iter()
        .filter_map(|request| match request {
            AY::Sync { label, .. } | AY::Gather { label, .. } => Some(label),
            _ => None,
        })
        .collect();
    assert_eq!(
        labels,
        [["joinMap battleon"; 6].as_slice(), &["joinMap"; 4]].concat()
    );
}

#[test]
fn equip_set_puts_on_the_gear_in_order_and_drinks_the_pots() {
    use crate::domain::inventory::ItemQuery;
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  yield* Army.start("ultras");
  console.log(yield* Army.equipSet("boss"));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            let item = |name: &str| ItemQuery::Name(name.into());
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Gear { .. }) => json!({
                    "safeClass": "Safe Class",
                    "safePot": "Safe Pot",
                    "class": "Main Class",
                    "weapon": "Sword",
                    "cape": null,
                    "helm": null,
                    "armor": null,
                    "pet": null,
                    "pots": ["Potion", "Elixir"],
                    "scroll": "Scroll",
                }),
                Request::Inventory(I::Equip { .. }) => json!(true),
                Request::Inventory(I::Item { query }) if *query == item("Potion") => {
                    json!({ "itemId": 1, "name": "Potion", "quantity": 3, "link": "" })
                }
                Request::Inventory(I::Item { query }) if *query == item("Elixir") => {
                    json!({ "itemId": 2, "name": "Elixir", "quantity": 1, "link": "Elixir" })
                }
                Request::Combat(C::UseSkill { .. }) => json!(true),
                Request::Inventory(I::Quantity { .. }) => json!(2),
                Request::Inventory(I::Use { .. }) => json!(true),
                Request::Army(AY::Gather { .. }) => json!([true, true]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let item = |name: &str| ItemQuery::Name(name.into());
    let equip = |name: &str| {
        Request::Inventory(I::Equip {
            query: item(name),
            wear: None,
        })
    };
    assert_eq!(
        requests,
        [
            Request::Army(AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            }),
            Request::Army(AY::Gear {
                name: "boss".into()
            }),
            equip("Safe Class"),
            equip("Safe Pot"),
            equip("Main Class"),
            equip("Safe Pot"),
            equip("Sword"),
            Request::Inventory(I::Item {
                query: item("Potion")
            }),
            equip("Potion"),
            Request::Combat(C::UseSkill {
                skill: serde_json::from_value(json!(5)).unwrap(),
                target: None,
                force: Some(true),
                wait_until_ready: Some(true),
            }),
            Request::Inventory(I::Quantity {
                query: item("Potion")
            }),
            Request::Inventory(I::Item {
                query: item("Elixir")
            }),
            Request::Inventory(I::Use {
                query: item("Elixir")
            }),
            equip("Scroll"),
            Request::Army(AY::Gather {
                label: "equipSet boss".into(),
                value: json!(true),
                timeout_ms: None
            }),
        ]
    );
}

#[test]
fn take_turns_passes_each_turn_on_and_leaves_when_stopped() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let turns = AtomicUsize::new(0);
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  let turns = 0;
  const rotation = yield* Army.takeTurns("taunt", {
    players: [2, 1],
    turn: function* () {
      turns += 1;
      if (turns === 1) return false;
      if (turns === 2) return true;
    },
  });
  yield* Script.sleep("50 millis");
  yield* rotation.stop();
  console.log(turns);
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                Request::Army(AY::Turn { .. }) if turns.fetch_add(1, Ordering::SeqCst) < 3 => {
                    json!(null)
                }
                Request::Army(AY::Turn { .. }) => return None,
                Request::Army(AY::Leave { .. }) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["3"]);
    let seen = player.seen();
    let held = seen
        .iter()
        .rev()
        .find_map(|seen| match seen {
            Seen::Call(id, Request::Army(AY::Turn { .. })) => Some(*id),
            _ => None,
        })
        .unwrap();
    assert!(seen.contains(&Seen::Cancel(held)), "{seen:?}");
    let turn = |acted: Option<bool>| AY::Turn {
        label: "taunt".into(),
        acted,
    };
    assert_eq!(
        army_requests(seen),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Rotate {
                label: "taunt".into(),
                players: vec![2, 1]
            },
            turn(None),
            turn(Some(false)),
            turn(Some(true)),
            turn(Some(false)),
            AY::Leave {
                label: "taunt".into()
            },
        ]
    );
}

#[test]
fn cancelling_before_or_during_delivery_identifies_the_original_acquisition() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect, Fiber, Scheduler } from "effect";
import { Army, Player } from "mira";

export default function* () {
  const start = Army.start("ultras");
  const rotations = [
    Army.takeTurns("heal", { players: [1], turn: function* () {} }),
    Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus" }]]),
  ];
  function* cancel(acquire) {
    for (const duringDelivery of [false, true]) {
      const delivering = yield* Deferred.make();
      let pause = false;
      const scheduler = new Scheduler.MixedScheduler();
      scheduler.shouldYield = () => {
        if (!pause) return false;
        pause = false;
        Deferred.doneUnsafe(delivering, Effect.void);
        return true;
      };
      const pending = yield* Effect.forkChild(
        Effect.provideService(acquire, Scheduler.Scheduler, scheduler),
        { startImmediately: true },
      );
      if (duringDelivery) {
        pause = true;
        yield* Deferred.await(delivering);
        if (acquire === start) {
          for (const rotation of rotations) {
            try {
              yield* rotation;
            } catch (error) {
              console.log(error.message);
            }
          }
        }
      }
      yield* Fiber.interrupt(pending);
    }
  }
  yield* cancel(Player.follow("Leader"));
  yield* cancel(start);
  yield* start;
  for (const rotation of rotations) yield* cancel(rotation);
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["Call Army.start before other army calls."; 2]
    );
    let mut seen = player.seen();
    assert_eq!(seen.pop(), Some(Seen::Ended));
    // The successful start separates the follow/start races from the rotation races.
    assert!(matches!(
        seen.remove(8),
        Seen::Call(_, Request::Army(AY::Start { .. }))
    ));
    assert_eq!(seen.len(), 16, "{seen:?}");
    for pair in seen.chunks(2) {
        assert!(
            matches!(pair, [Seen::Call(id, _), Seen::Cancel(cancelled)] if id == cancelled),
            "{pair:?}"
        );
    }
}

#[test]
fn each_rotation_callback_closes_its_subscriptions_before_the_next_turn_or_stop() {
    use scripting::{army::Request as AY, feeds::Request as F, packets::Request as PK};
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect } from "effect";
import { Army, Packets } from "mira";

export default function* () {
  yield* Army.start("ultras");
  for (const taunting of [false, true]) {
    const ready = yield* Deferred.make();
    let count = 0;
    function* act() {
      yield* Packets.subscribe();
      count++;
      if (taunting && count === 1) yield* Effect.never; // skipWhen times out.
      if (count === 3) {
        yield* Deferred.succeed(ready, undefined);
        yield* Effect.never;
      }
      return false;
    }
    const rotation = taunting
      ? yield* Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus", skipWhen: act }]])
      : yield* Army.takeTurns("heal", { players: [1], turn: act });
    yield* Deferred.await(ready);
    yield* rotation.stop();
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                Request::Army(AY::TauntTurn { .. }) => json!({ "lease": 1, "assignment": 0 }),
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let mut open = None;
    let mut closed = 0;
    for event in player.seen() {
        match event {
            Seen::Call(_, Request::Packets(PK::Subscribe { id, .. })) => {
                assert!(open.replace(id).is_none());
            }
            Seen::Call(_, Request::Feeds(F::Close { id })) => {
                assert_eq!(open.take(), Some(id));
                closed += 1;
            }
            Seen::Call(_, Request::Army(_)) => assert_eq!(open, None),
            _ => {}
        }
    }
    assert_eq!(closed, 6);
}

#[test]
fn a_background_acquisition_that_finishes_during_cleanup_is_released_once() {
    use scripting::{army::Request as AY, follow::Request as FO};
    for (acquire, release) in [
        (r#"Player.follow("Leader")"#, Request::Follow(FO::Stop)),
        (
            r#"Army.takeTurns("heal", { players: [1], turn: function* () {} })"#,
            Request::Army(AY::Leave {
                label: "heal".into(),
            }),
        ),
        (
            r#"Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus" }]])"#,
            Request::Army(AY::TauntLeave),
        ),
    ] {
        let player = FakePlayer::default();
        let source = r#"import { Effect, Fiber } from "effect";
import { Army, Player, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  const pending = yield* Effect.forkChild(Effect.uninterruptible(ACQUIRE), { startImmediately: true });
  try {
    yield* Script.exit();
  } finally {
    yield* Player.getHp();
    console.log((yield* Fiber.await(pending))._tag);
  }
}
"#.replace("ACQUIRE", acquire);
        let finished = start(
            &Folder::new(&[("main.ts", &source)]),
            "main.ts",
            Limits::default(),
            player.answering(|request, held| match request {
                Request::Army(AY::Start { .. }) => Some(Ok(army_info())),
                Request::Follow(FO::Start { .. })
                | Request::Army(AY::Rotate { .. } | AY::LoopTaunt { .. }) => None,
                Request::Player(P::Hp) => {
                    let call = held.pop().unwrap();
                    let active = matches!(call.request, Request::Army(AY::Rotate { .. }));
                    call.reply
                        .send(Ok(if active { json!(true) } else { json!(null) }));
                    Some(Ok(json!(100)))
                }
                _ => Some(Ok(json!(null))),
            }),
        )
        .finish();
        assert!(
            matches!(finished.outcome, Outcome::Exited { .. }),
            "{:?}",
            finished.outcome
        );
        let seen = player.seen();
        assert!(
            matches!(seen.as_slice(), [
            Seen::Call(_, Request::Army(AY::Start { .. })),
            Seen::Call(_, _), Seen::Call(_, Request::Player(P::Hp)), Seen::Call(_, request), Seen::Ended
        ] if *request == release),
            "{acquire}: {seen:?}"
        );
        assert_eq!(finished.logs, ["Failure"]);
    }
}

#[test]
fn exiting_stops_both_rotations_before_script_cleanup() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Army, Player, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  let cleaning = false;
  function* act() {
    if (cleaning) console.log("acted during cleanup");
    yield* Script.sleep("40 millis");
    return true;
  }
  try {
    yield* Army.takeTurns("turns", { players: [1], turn: act });
    yield* Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus", skipWhen: act }]]);
    yield* Script.exit().pipe(Effect.ensuring(Player.getHp()));
  } finally {
    cleaning = true;
    yield* Player.joinMap("battleon");
    yield* Script.sleep("200 millis");
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Player(P::Hp) => json!(100),
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) | Request::Player(P::JoinMap { .. }) => {
                    json!(true)
                }
                Request::Army(AY::TauntTurn { .. }) => json!({ "lease": 1, "assignment": 0 }),
                Request::Army(
                    AY::Turn { .. } | AY::Leave { .. } | AY::LoopTaunt { .. } | AY::TauntLeave,
                ) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert!(matches!(finished.outcome, Outcome::Exited { .. }));
    assert!(finished.logs.is_empty(), "{:?}", finished.logs);
    let seen = player.seen();
    let cleanup = seen
        .iter()
        .position(|event| matches!(event, Seen::Call(_, Request::Player(P::JoinMap { .. }))))
        .unwrap();
    let finalizer = seen
        .iter()
        .position(|event| matches!(event, Seen::Call(_, Request::Player(P::Hp))))
        .unwrap();
    assert!(finalizer < cleanup);
    let before = army_requests(seen.into_iter().take(finalizer).collect());
    assert!(before.contains(&AY::Leave {
        label: "turns".into()
    }));
    assert!(before.contains(&AY::TauntLeave));
}

#[test]
fn exiting_from_a_rotation_preserves_callback_cleanup_failures() {
    use scripting::army::Request as AY;
    for rotation in [
        r#"Army.takeTurns("turns", { players: [1], turn: act })"#,
        r#"Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus", skipWhen: act }]])"#,
    ] {
        let finished = start(
            &Folder::new(&[(
                "main.ts",
                &format!(
                    r#"import {{ Army, Script }} from "mira";

export default function* () {{
  yield* Army.start("ultras");
  function* act() {{
    try {{
      yield* Script.exit();
    }} finally {{
      throw new Error("rotation cleanup failed");
    }}
  }}
  yield* {rotation};
  yield* Script.sleep(Infinity);
}}
"#
                ),
            )]),
            "main.ts",
            Limits::default(),
            FakePlayer::default().answering(|request, _| {
                Some(Ok(match request {
                    Request::Army(AY::Start { .. }) => army_info(),
                    Request::Army(AY::Rotate { .. }) => json!(true),
                    Request::Army(AY::TauntTurn { .. }) => json!({ "lease": 1, "assignment": 0 }),
                    Request::Army(
                        AY::Turn { .. } | AY::Leave { .. } | AY::LoopTaunt { .. } | AY::TauntLeave,
                    ) => json!(null),
                    other => panic!("unexpected {other:?}"),
                }))
            }),
        )
        .finish();
        assert_eq!(
            failure(&finished.outcome).0,
            "rotation cleanup failed",
            "{rotation}"
        );
    }
}

#[test]
fn a_turn_that_fails_fails_the_script_and_leaves_the_rotation() {
    use scripting::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.takeTurns("taunt", {
    players: [1, 2],
    turn: function* () {
      throw new Error("no scroll");
    },
  });
  yield* Script.sleep("1 minute");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                Request::Army(AY::Turn { .. } | AY::Leave { .. }) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(failure(&finished.outcome).0, "no scroll");
    assert!(army_requests(player.seen()).contains(&AY::Leave {
        label: "taunt".into()
    }));
}

#[test]
fn stopping_a_follow_again_leaves_a_later_follow_running() {
    use scripting::follow::Request as FO;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const first = yield* Player.follow("Leader");
  yield* first.stop();
  yield* Player.follow("Other");
  yield* first.stop();
  yield* Player.getHp();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, held| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                held.pop().unwrap().reply.send(Ok(json!(null)));
                Some(Ok(json!(null)))
            }
            Request::Player(P::Hp) => Some(Ok(json!(100))),
            other => panic!("unexpected {other:?}"),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Player(P::Hp)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn a_move_that_fails_while_stopping_a_follow_fails_the_script() {
    use scripting::follow::Request as FO;
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const following = yield* Player.follow("Leader");
  yield* following.stop();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, held| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                held.pop()
                    .unwrap()
                    .reply
                    .send(Err(OperationError::Refused("move failed")));
                Some(Ok(json!(null)))
            }
            other => panic!("unexpected {other:?}"),
        }),
    )
    .finish();
    assert!(failure(&finished.outcome).0.contains("move failed"));
}

#[test]
fn a_stop_whose_caller_gives_up_is_not_cancelled() {
    use scripting::follow::Request as FO;
    let player = FakePlayer::default();
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player, Wait } from "mira";

export default function* () {
  const following = yield* Player.follow("Leader");
  const stopped = yield* Wait.until(
    function* () {
      yield* following.stop();
      return true;
    },
    { timeout: "20 millis" },
  );
  console.log(`stopped ${stopped}`);
}
"#,
    )]);
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next | FO::Stop) => None,
            other => panic!("unexpected {other:?}"),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the caller timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        started
            .outcome
            .recv_timeout(Duration::from_millis(50))
            .is_err()
    );
    for call in player.held.lock().unwrap().drain(..) {
        call.reply.send(Ok(json!(null)));
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["stopped false"]);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn following_logs_why_it_is_stuck_and_stop_waits_for_it_to_end() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use scripting::follow::Request as FO;
    let player = FakePlayer::default();
    let nexts = AtomicUsize::new(0);
    let released = Arc::new(AtomicBool::new(false));
    let checked = released.clone();
    let release = |held: &mut Vec<Call>, wanted: fn(&Request) -> bool| {
        let position = held.iter().position(|call| wanted(&call.request))?;
        Some(held.remove(position))
    };
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const following = yield* Player.follow(" Leader ");
  yield* Player.getHp();
  yield* following.stop();
  yield* Player.getMp();
  yield* following.stop();
  console.log("done");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            let hp = |request: &Request| matches!(request, Request::Player(P::Hp));
            let next = |request: &Request| matches!(request, Request::Follow(FO::Next));
            Some(Ok(match request {
                Request::Follow(FO::Start { .. }) => json!(null),
                Request::Follow(FO::Next) => match nexts.fetch_add(1, Ordering::SeqCst) {
                    0 => json!({ "reason": "lockedZone" }),
                    1 => json!({ "reason": "server", "server": "Yorumi", "message": "Server is full." }),
                    _ => {
                        if let Some(call) = release(held, hp) {
                            call.reply.send(Ok(json!(100)));
                        }
                        return None;
                    }
                },
                Request::Player(P::Hp) if held.iter().any(|call| next(&call.request)) => json!(100),
                Request::Player(P::Hp) => return None,
                Request::Follow(FO::Stop) => {
                    if let Some(call) = release(held, next) {
                        let released = released.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(200));
                            released.store(true, Ordering::SeqCst);
                            call.reply.send(Ok(json!(null)));
                        });
                    }
                    json!(null)
                }
                Request::Player(P::Mp) => {
                    assert!(checked.load(Ordering::SeqCst), "stop returned before next did");
                    json!(50)
                }
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "warn: Leader is in a locked zone. Still trying.",
            "warn: Couldn't switch to Yorumi: Server is full. Still trying.",
            "done",
        ]
    );
    let follows: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Follow(request)) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        follows,
        [
            FO::Start {
                username: " Leader ".into()
            },
            FO::Next,
            FO::Next,
            FO::Next,
            FO::Stop,
        ]
    );
}

#[test]
fn stopping_a_script_waits_for_follow_before_joining_a_map_in_cleanup() {
    use scripting::follow::Request as FO;
    let player = FakePlayer::default();
    let (stopping, stopped) = mpsc::channel();
    let grace = Duration::from_millis(150);
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player, Script } from "mira";

export default function* () {
  yield* Player.follow("Leader");
  try {
    console.log("following");
    yield* Script.sleep(Infinity);
  } finally {
    yield* Player.joinMap("battleon");
  }
}
"#,
    )]);
    let started = start(
        &folder,
        "main.ts",
        Limits {
            stop_grace: grace,
            ..Limits::default()
        },
        player.answering(move |request, _| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                stopping.send(()).unwrap();
                None
            }
            Request::Player(P::JoinMap { .. }) => Some(Ok(json!(true))),
            other => panic!("unexpected {other:?}"),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started following");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        started
            .outcome
            .recv_timeout(Duration::from_millis(200))
            .is_err(),
        "the script ended while sleeping forever"
    );
    started.run.stop();
    stopped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(started.outcome.recv_timeout(grace * 2).is_err());
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
            ]
        ),
        "{seen:?}"
    );
    for call in player.held.lock().unwrap().drain(..) {
        let value = match call.request {
            Request::Follow(FO::Next) => json!({ "reason": "room" }),
            Request::Follow(FO::Stop) => json!(null),
            other => panic!("unexpected {other:?}"),
        };
        call.reply.send(Ok(value));
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs, ["following"]);
    assert!(matches!(
        player.seen().as_slice(),
        [
            Seen::Call(_, Request::Player(P::JoinMap { .. })),
            Seen::Ended
        ]
    ));
}
