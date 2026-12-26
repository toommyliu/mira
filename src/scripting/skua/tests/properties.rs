use super::*;

#[tokio::test]
async fn property_replies_match_the_skua_v1_requests() {
    let fixtures: Map<String, Json> =
        serde_json::from_str(include_str!("../../../../skua/Fixtures/properties-v1.json")).unwrap();
    let feeds = Tab::default().feeds();
    let events = Events::default();
    for (name, fixture) in fixtures {
        let misc_free = if name == "miscOverfull" { -2.0 } else { 4.0 };
        let loader = FakeLoader::new(move |callback, args| {
            let arg = args.first();
            Ok(match callback {
                "skua.questReady" => {
                    assert_eq!(args, [Flash::Number(42.0), Flash::Bool(true)]);
                    Flash::Bool(true)
                }
                "skua.freeSlots" => match arg {
                    Some(Flash::String(kind)) => Flash::Number(match kind.as_str() {
                        "bag" => -2.0,
                        "misc" => misc_free,
                        "bank" => 30.0,
                        "house" => -13.0,
                        _ => panic!("{kind}"),
                    }),
                    _ => panic!("{args:?}"),
                },
                "player.getMap" => Flash::String("Town".into()),
                "player.getPosition" => {
                    Flash::List(vec![Flash::Number(31.0), Flash::Number(-24.0)])
                }
                "skua.mapLoaded" | "auth.isLoggedIn" => Flash::Bool(true),
                "skua.mapTitle" => Flash::String("Map Town-2".into()),
                "skua.currentMonsters" => {
                    Flash::String(r#"[{"strFrame":"den","MonMapID":4}]"#.into())
                }
                "skua.selfAuras" => Flash::String(r#"[{"nam":"Haste"}]"#.into()),
                "skua.targetAuras" => Flash::String(r#"[{"nam":"Slow"}]"#.into()),
                _ => panic!("{callback}"),
            })
        });
        let calls::ScriptRequest::Skua(request) = asked(fixture["request"].clone()).unwrap() else {
            panic!("expected a Skua request for {name}");
        };
        if let Request::Wait { timeout_ms, .. } = &request {
            assert_eq!(*timeout_ms, Some(700));
        }
        let reply = serve(
            &loader,
            false,
            |wants| events.subscribe_unbounded(wants),
            &CounterAttacks::default(),
            &feeds,
            request,
        )
        .await;
        assert_eq!(reply.unwrap(), fixture["ok"], "{name}");
        assert_eq!(loader.total_calls(), 1, "{name}");
    }
}

#[tokio::test]
async fn position_defaults_each_coordinate_independently() {
    let loader = FakeLoader::new(|callback, _| {
        assert_eq!(callback, "player.getPosition");
        Ok(Flash::List(vec![Flash::Null, Flash::Number(8.0)]))
    });
    let feeds = Tab::default().feeds();
    assert_eq!(
        serve(
            &loader,
            false,
            |_| unreachable!(),
            &CounterAttacks::default(),
            &feeds,
            Request::Position
        )
        .await,
        Ok(json!({"x": null, "y": "8"}))
    );
    assert_eq!(loader.total_calls(), 1);
}
