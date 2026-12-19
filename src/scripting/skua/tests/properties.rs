use super::*;
use crate::bridge::BridgeError;

#[test]
fn property_replies_match_the_skua_v1_requests() {
    let fixtures: Map<String, Json> =
        serde_json::from_str(include_str!("../../../../skua/Fixtures/properties-v1.json")).unwrap();
    let feeds = Tab::default().feeds();
    for (name, fixture) in fixtures {
        let misc_used = if name == "miscOverfull" { 9.0 } else { 3.0 };
        let loader = FakeLoader::new(move |callback, args| {
            let arg = args.first();
            Ok(match callback {
                "inventory.getSlots" => Flash::Number(10.0),
                "skua.inventoryBagUsedSlots" => Flash::Number(12.0),
                "skua.inventoryMiscSlots" => Flash::Number(7.0),
                "skua.inventoryMiscUsedSlots" => Flash::Number(misc_used),
                "bank.getSlots" => Flash::Number(40.0),
                "bank.getUsedSlots" => Flash::Number(10.0),
                "house.getSlots" => Flash::Number(20.0),
                "house.getUsedSlots" => Flash::Number(7.0),
                "player.getMap" => Flash::String("Town".into()),
                "flash.isNull" => {
                    Flash::Bool(arg == Some(&Flash::String("mcConnDetail.stage".into())))
                }
                "flash.getGameObject" => match arg {
                    Some(Flash::String(path)) => Flash::String(
                        match path.as_str() {
                            "world.myAvatar.pMC.x" => "31",
                            "world.myAvatar.pMC.y" => "-24",
                            "world.mapLoadInProgress" => "false",
                            "ui.mcInterface.areaList.title.t1.text" => r#""Map Town-2""#,
                            "sfc.isConnected" => "true",
                            _ => panic!("{path}"),
                        }
                        .into(),
                    ),
                    _ => panic!("{args:?}"),
                },
                "skua.getMonsters" => Flash::String(r#"[{"strFrame":"den","MonMapID":4}]"#.into()),
                "player.getCell" => Flash::String("Den".into()),
                "flash.getGameObjectS" => {
                    assert_eq!(args, [Flash::String("loginInfo.strUsername".into())]);
                    Flash::String(r#""Hero""#.into())
                }
                "skua.GetPlayerAura" => {
                    assert_eq!(args, [Flash::String("hero".into())]);
                    Flash::String(r#"[{"nam":"Haste"}]"#.into())
                }
                "skua.getTargetMonster" => Flash::String(r#"{"monmapid":"4","MonID":3}"#.into()),
                "skua.GetMonsterAuraByID" => {
                    assert_eq!(args, [Flash::Number(4.0)]);
                    Flash::String(r#"[{"nam":"Slow"}]"#.into())
                }
                _ => panic!("{callback}"),
            })
        });
        let calls::ScriptRequest::Skua(request) = asked(fixture["request"].clone()).unwrap() else {
            panic!("expected a Skua request for {name}");
        };
        let reply = serve(&loader, false, |_| unreachable!(), &feeds, request);
        assert_eq!(reply.unwrap(), fixture["ok"], "{name}");
        assert_eq!(
            loader.total_calls(),
            if name == "fullName" { 3 } else { 2 },
            "{name}"
        );
    }
}

#[test]
fn position_reads_each_coordinate_even_without_a_ready_avatar() {
    let loader = FakeLoader::new(|callback, args| match (callback, args.first()) {
        ("player.hasAvatar", _) => Ok(Flash::Bool(false)),
        ("flash.getGameObject", Some(Flash::String(path))) => match path.as_str() {
            "world.myAvatar.pMC.x" => Err(BridgeError::Stopped),
            "world.myAvatar.pMC.y" => Ok(Flash::String("8".into())),
            _ => panic!("{path}"),
        },
        _ => panic!("{callback}"),
    });
    let feeds = Tab::default().feeds();
    assert_eq!(
        serve(
            &loader,
            false,
            |_| unreachable!(),
            &feeds,
            Request::Position
        ),
        Ok(json!({"x": null, "y": "8"}))
    );
    assert_eq!(loader.total_calls(), 2);
}

#[test]
fn invalid_target_ids_do_not_query_monster_zero() {
    for raw in [r#"{"MonMapID":null}"#, r#"{"MonMapID":"bad"}"#] {
        let loader = FakeLoader::new(move |callback, _| {
            assert_eq!(callback, "skua.getTargetMonster");
            Ok(Flash::String(raw.into()))
        });
        let feeds = Tab::default().feeds();
        assert_eq!(
            serve(
                &loader,
                false,
                |_| unreachable!(),
                &feeds,
                Request::TargetAuras
            ),
            Ok(json!({"target":raw}))
        );
        assert_eq!(loader.total_calls(), 1);
    }
}

#[test]
fn aura_lookup_errors_stay_distinct_from_subject_read_errors() {
    let loader = FakeLoader::new(|callback, _| match callback {
        "flash.getGameObjectS" => Ok(Flash::String(r#""Hero""#.into())),
        "skua.getTargetMonster" => Ok(Flash::String("{}".into())),
        "skua.GetPlayerAura" | "skua.GetMonsterAuraByID" => Err(BridgeError::Stopped),
        _ => panic!("{callback}"),
    });
    let feeds = Tab::default().feeds();
    let read = |request| serve(&loader, false, |_| unreachable!(), &feeds, request);
    assert_eq!(
        read(Request::SelfAuras),
        Ok(json!({"error":"the player has stopped"}))
    );
    assert_eq!(
        read(Request::TargetAuras),
        Ok(json!({"target":"{}", "id":0, "error":"the player has stopped"}))
    );
    assert_eq!(loader.total_calls(), 4);
}

#[test]
fn free_slots_preserve_independent_path_defaults_and_callback_errors() {
    let loader = FakeLoader::new(|callback, _| match callback {
        "house.getUsedSlots" | "skua.inventoryBagUsedSlots" => Ok(Flash::Number(3.0)),
        "bank.getSlots" => Ok(Flash::Number(5.0)),
        _ => Err(BridgeError::Stopped),
    });
    let feeds = Tab::default().feeds();
    let read = |request| serve(&loader, false, |_| unreachable!(), &feeds, request);
    assert_eq!(read(Request::BagFreeSlots), Ok(json!(-3)));
    assert_eq!(read(Request::HouseFreeSlots), Ok(json!(-3)));
    assert_eq!(read(Request::BankFreeSlots), Ok(json!(5)));
    assert_eq!(
        read(Request::MiscFreeSlots),
        Err(BridgeError::Stopped.into())
    );
    assert_eq!(loader.total_calls(), 7);
}

#[test]
fn unavailable_objects_skip_dependent_reads() {
    let loader = FakeLoader::new(|callback, _| {
        Ok(match callback {
            "flash.isNull" => Flash::Bool(true),
            "flash.getGameObject" => Flash::String("true".into()),
            "flash.getGameObjectS" => return Err(BridgeError::Stopped),
            "skua.getMonsters" => Flash::String("[]".into()),
            _ => panic!("{callback}"),
        })
    });
    let feeds = Tab::default().feeds();
    let read = |request| serve(&loader, false, |_| unreachable!(), &feeds, request);
    assert_eq!(read(Request::MapName), Ok(Json::Null));
    assert_eq!(read(Request::IsConnected), Ok(json!(false)));
    assert_eq!(read(Request::MapLoaded), Ok(json!(false)));
    assert_eq!(read(Request::MapTitle), Ok(Json::Null));
    assert_eq!(read(Request::SelfAuras), Ok(Json::Null));
    assert_eq!(read(Request::CurrentMonsters), Ok(Json::Null));
    assert_eq!(loader.total_calls(), 6);
}
