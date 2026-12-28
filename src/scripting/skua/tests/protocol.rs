use super::*;

#[test]
fn v1_calls_dialogs_and_notifications_reach_the_session() {
    let (ours, mut runner) = UnixStream::pair().unwrap();
    runner
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let (sent, player) = mpsc::channel();
    harness.session.channels.player = Rc::new(move |message| sent.send(message).unwrap());
    let (sent, dialogs) = mpsc::channel();
    harness.session.channels.dialogs = Rc::new(move |message| sent.send(message).unwrap());
    let v1 = protocol();
    let receive = |name: &str| {
        let frame = serde_json::from_value(v1[name].clone()).unwrap();
        harness.session.handle(frame)
    };
    assert_eq!(receive("call"), None);
    let ToPlayer::Call(call) = player.try_recv().unwrap() else {
        panic!("expected a player call");
    };
    assert_eq!((call.run, call.id), (RunId(7), CallId(3)));
    assert_eq!(
        call.request,
        calls::ScriptRequest::Skua(Request::Call {
            function: "flash.getGameObject".into(),
            args: vec![json!("world.strFrame")],
        })
    );
    assert_eq!(receive("cancel"), None);
    assert!(matches!(
        player.try_recv(),
        Ok(ToPlayer::Cancel { run, id }) if run == call.run && id == call.id
    ));
    assert!(matches!(
        dialogs.try_recv(),
        Ok(ToDialogs::Close(id)) if id == call.id
    ));
    assert_eq!(receive("ask"), None);
    let ToDialogs::Open(dialog) = dialogs.try_recv().unwrap() else {
        panic!("expected a dialog");
    };
    assert_eq!(
        dialog.request,
        dialog::Request::Confirm {
            message: "Continue?".into(),
            title: Some("Trip".into()),
            confirm: Some("Yes".into()),
            cancel: Some("No".into()),
        }
    );
    dialog.accept("");
    let Ok(Command::Reply { id, reply }) = harness.commands.try_recv() else {
        panic!("expected the dialog answer");
    };
    harness.session.reply(id, reply);
    assert_eq!(next(&mut runner), v1["answer"]);
    assert_eq!(receive("warning"), None);
    assert_eq!(harness.logs.try_recv().unwrap(), v1["warning"]["text"]);
    assert_eq!(receive("log"), None);
    assert_eq!(
        harness.logs.try_recv().unwrap(),
        "/Scripts/Trip.cs 4 hello Last_Stop True 1.5 Town 42 Enter"
    );
    assert_eq!(receive("completed"), Some(Outcome::Completed));
    assert_eq!(
        receive("failed"),
        Some(Outcome::Failed {
            message: "the subscription is closed".into(),
            stack: Some("at Trip.ScriptMain()".into()),
        })
    );
    for (id, reply, name) in [
        (1, Ok(Json::Null), "subscribed"),
        (1, Err(OperationError::Closed), "error"),
        (2, Ok(v1["notifications"]["ok"].clone()), "notifications"),
        (5, Ok(v1["lagged"]["ok"].clone()), "lagged"),
        (3, Ok(json!(r#""Enter""#)), "reply"),
    ] {
        harness.session.reply(CallId(id), reply);
        assert_eq!(next(&mut runner), v1[name]);
    }
}

#[test]
fn skua_options_end_with_the_run_and_keep_player_edits_even_after_a_partial_restore() {
    use crate::{automation::settings::Automation, scripting::tests::player_with_loader};

    let (ours, _runner) = UnixStream::pair().unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let tab = Automation::default();
    harness.session.channels.player = player_with_loader(
        tab.clone(),
        Rc::new(FakeLoader::new(|name, _| {
            panic!("unexpected game call {name}")
        })),
    );

    let run = harness.session.channels.run;
    let update = |id, domain: &str, field: &str, value: Json| {
        harness.session.handle(Inbound::Call {
            run: run.0,
            id,
            request: json!({ "domain": domain, "op": "update", (field): value }),
        });
        assert!(matches!(
            harness.commands.try_recv(),
            Ok(Command::Reply { reply: Ok(_), .. })
        ));
    };
    update(1, "autoRelogin", "enabled", json!(true));
    update(2, "autoRelogin", "server", json!("Twilly"));
    update(3, "settings", "hidePlayers", json!(true));
    update(4, "settings", "walkSpeed", json!(20));
    assert!(tab.auto_relogin().enabled);
    assert_eq!(tab.auto_relogin().server.as_deref(), Some("Twilly"));
    assert!(tab.game_settings().hide_players);
    assert_eq!(tab.game_settings().walk_speed, 20);

    tab.update_auto_relogin(|settings| {
        settings.server = Some("Artix".into());
        settings.retries = 7;
    });
    tab.update_game_settings(|settings| settings.walk_speed = 15);
    update(5, "autoRelogin", "server", Json::Null);
    update(6, "settings", "walkSpeed", json!(8));

    (harness.session.channels.player)(ToPlayer::Ended(run));
    assert!(!tab.auto_relogin().enabled);
    assert_eq!(tab.auto_relogin().server.as_deref(), Some("Artix"));
    assert_eq!(tab.auto_relogin().retries, 7);
    assert!(!tab.game_settings().hide_players);
    assert_eq!(tab.game_settings().walk_speed, 15);
}

#[test]
fn skua_registries_keep_player_edits_after_an_unsupported_call_or_hard_stop() {
    use crate::{
        automation::{quests::Registered, settings::Automation},
        domain::inventory::ItemQuery,
        scripting::tests::player_with_loader,
    };

    for shutdown in [false, true] {
        let (ours, mut runner) = UnixStream::pair().unwrap();
        runner
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut harness = harness(Worker::connected(ours), STOP_GRACE);
        let tab = Automation::default();
        tab.update_drops(|s| s.items.push(ItemQuery::Name("Ore".into())));
        let boosts = tab.update_boosts(|s| s.items.push(ItemQuery::ItemId { item_id: 5 }));
        let quests = tab.update_quests(|s| {
            s.register([Registered {
                quest_id: 7,
                reward_item_id: Some(50),
            }]);
        });
        let loader = Rc::new(FakeLoader::new(|callback, _| {
            assert_eq!(callback, "flash.getGameObject");
            Err(bridge::BridgeError::Unsupported(
                "world.unknownGameplayField".into(),
            ))
        }));
        let player = player_with_loader(tab.clone(), loader.clone());
        harness.session.channels.player = player.clone();
        let run_id = harness.session.channels.run;
        let clock = Clock::new();
        let outcome = thread::scope(|scope| {
            let tab = tab.clone();
            let stop = clock.clone();
            scope.spawn(move || {
                let start = next(&mut runner);
                let run = &start["run"];
                let mut id = 0;
                let mut call = |request: Json| {
                    id += 1;
                    frame(&mut runner, json!({ "type": "call", "run": run, "id": id, "request": request }));
                    let reply = next(&mut runner);
                    assert_eq!(reply["id"], id);
                    assert!(reply.get("ok").is_some(), "{reply}");
                };
                let domains = ["dropRegistry", "boostRegistry", "questRegistry"];
                if shutdown {
                    for domain in domains {
                        call(json!({ "domain": domain, "op": "unregisterAll" }));
                    }
                } else {
                    call(json!({ "domain": "dropRegistry", "op": "unregister", "items": ["Ore"] }));
                    call(json!({ "domain": "boostRegistry", "op": "unregister", "items": [{ "itemId": 5 }] }));
                    call(json!({ "domain": "questRegistry", "op": "unregister", "questIds": [7] }));
                }
                call(json!({ "domain": "dropRegistry", "op": "register", "items": ["Gem"] }));
                call(json!({ "domain": "boostRegistry", "op": "register", "items": [{ "itemId": 9 }] }));
                call(json!({ "domain": "questRegistry", "op": "register", "quests": [{ "questId": 8 }] }));
                for domain in domains {
                    call(json!({ "domain": domain, "op": "configure", "enabled": false }));
                }
                assert_eq!(json!(tab.drops().items), json!(["Gem"]));
                assert_eq!(json!(tab.boosts().items), json!([{ "itemId": 9 }]));
                assert_eq!(json!(tab.quests().quests), json!([{ "questId": 8, "rewardItemId": null }]));
                assert!(!tab.drops().config.enabled);
                assert!(!tab.boosts().config.enabled);
                assert!(!tab.quests().config.enabled);

                tab.update_drops(|s| {
                    s.items.push(ItemQuery::Name("Cape".into()));
                    s.config.reject_others = true;
                });
                call(json!({ "domain": "dropRegistry", "op": "configure", "rejectOthers": false }));
                assert!(!tab.drops().config.reject_others);
                if shutdown {
                    stop.stop_now();
                    harness.inbox.send(Command::Shutdown).unwrap();
                } else {
                    frame(&mut runner, json!({
                        "type": "call", "run": run, "id": id + 1,
                        "request": { "domain": "skua", "op": "call", "function": "flash.getGameObject",
                            "args": ["world.unknownGameplayField"] }
                    }));
                }
                assert_eq!(next(&mut runner), protocol()["stop"]);
            });
            run(harness.session, &clock, &harness.commands)
        });
        if shutdown {
            assert_eq!(outcome, Outcome::Stopped);
            assert!(clock.cut_short());
        } else {
            assert!(
                matches!(outcome, Outcome::Failed { message, .. } if message.contains("world.unknownGameplayField"))
            );
        }
        assert_eq!(loader.total_calls(), usize::from(!shutdown));
        player(ToPlayer::Ended(run_id));
        let drops = tab.drops();
        assert_eq!(json!(drops.items), json!(["Ore", "Cape"]));
        assert!(drops.config.enabled && drops.config.reject_others);
        assert_eq!(tab.boosts(), boosts);
        assert_eq!(tab.quests(), quests);
    }
}
