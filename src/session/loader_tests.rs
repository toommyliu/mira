use super::Session;
use crate::bridge::{EXPORTS, Loader, from_json, to_json};
use async_channel::{Receiver, Sender};
use ruffle_core::{
    PlayerBuilder,
    backend::navigator::{
        ErrorResponse, NavigationMethod, NavigatorBackend, NullExecutor, NullSpawner, OwnedFuture,
        Request, SuccessResponse, fetch_path,
    },
    indexmap::IndexMap,
    loader::Error,
    socket::{SocketAction, SocketHandle},
    tag_utils::SwfMovie,
};
use serde_json::{Value as Json, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::{ParseError, Url};

struct Offline(NullSpawner, PathBuf);

impl NavigatorBackend for Offline {
    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        Url::parse(url)
    }

    fn pre_process_url(&self, url: Url) -> Url {
        url
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        fetch_path(self, "fixture", request.url(), Some(&self.1))
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.0.spawn_local(future);
    }

    fn navigate_to_url(
        &self,
        _: &str,
        _: &str,
        _: Option<(NavigationMethod, IndexMap<String, String>)>,
    ) {
        panic!("unexpected navigation")
    }

    fn connect_socket(
        &mut self,
        _: String,
        _: u16,
        _: Duration,
        _: SocketHandle,
        _: Receiver<Vec<u8>>,
        _: Sender<SocketAction>,
    ) {
        panic!("unexpected socket")
    }
}

fn game_fixture(categorized: bool) -> PathBuf {
    let sdk = std::env::var_os("AS3_SDK")
        .or_else(|| std::env::var_os("FLEX_HOME"))
        .unwrap();
    let root = PathBuf::from(format!("target/loader-fixture-{}", std::process::id()));
    let game = root.join("game.aq.com/game");
    fs::create_dir_all(game.join("api/data")).unwrap();
    fs::create_dir_all(game.join("gamefiles")).unwrap();
    fs::write(
        game.join("api/data/gameversion"),
        r#"{"sFile":"Game.swf","sVersion":"42"}"#,
    )
    .unwrap();
    let ui = root.join("ui");
    fs::create_dir_all(&ui).unwrap();
    for name in ["MonsterMC", "cProto"] {
        fs::write(
            ui.join(format!("{name}.as")),
            format!("package {{ import flash.display.MovieClip; public class {name} extends MovieClip {{}} }}"),
        )
        .unwrap();
    }
    let starters = root.join("starters");
    fs::create_dir_all(&starters).unwrap();
    for part in ["PeasantMHip", "PeasantMHand", "PeasantFHip", "PeasantFHand"] {
        fs::write(
            starters.join(format!("{part}.as")),
            format!(
                "package {{ import flash.display.MovieClip; public class {part} extends MovieClip {{}} }}"
            ),
        )
        .unwrap();
    }
    let builds: Vec<_> = [
        (
            "PeasantMChest",
            "classes/M/peasant_skin.swf",
            "private static const PARTS:Array = [PeasantMHip, PeasantMHand];",
        ),
        (
            "PeasantFChest",
            "classes/F/peasant_skin.swf",
            "private static const PARTS:Array = [PeasantFHip, PeasantFHand];",
        ),
        ("sword01", "items/swords/sword01.swf", ""),
    ]
    .into_iter()
    .map(|(class, file, extra)| {
        let source = starters.join(format!("{class}.as"));
        fs::write(
            &source,
            format!(
                "package {{ import flash.display.MovieClip; public class {class} extends MovieClip {{ {extra} }} }}"
            ),
        )
        .unwrap();
        let output = game.join("gamefiles").join(file);
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        Command::new(Path::new(&sdk).join("bin/mxmlc"))
            .arg(format!("-source-path={}", starters.display()))
            .arg(format!("-output={}", output.display()))
            .arg(source)
            .spawn()
            .unwrap()
    })
    .collect();
    let mut compiler = Command::new(Path::new(&sdk).join("bin/mxmlc"));
    if categorized {
        compiler.arg("-includes=InvCat");
    }
    assert!(
        compiler
            .arg(format!("-source-path=as3/tests,{}", ui.display()))
            .args([
                "-target-player=32.0",
                "-static-link-runtime-shared-libraries=true"
            ])
            .arg(format!(
                "-output={}",
                game.join("gamefiles/Game.swf").display()
            ))
            .arg("as3/tests/Game.as")
            .status()
            .unwrap()
            .success()
    );
    for mut build in builds {
        assert!(build.wait().unwrap().success());
    }
    root
}

#[test]
#[ignore = "requires AS3_SDK to compile the offline game"]
fn loader_callbacks() {
    let root = game_fixture(true);
    with_game(&root, |game, advance| {
        assert_eq!(game.get("versionAtAttach"), "42");
        verify_callbacks(game, advance);
        game.check_classic_drop_names();
        game.check_skua_jumps(advance);
        game.check_server_selection();
        // Ignoring the target must still honor the skill's resource requirements.
        game.set("world.actions.active.2.sp", json!(1));
        assert_eq!(game.call("skua.canUseSkill", json!([2, true])), "false");
    });
    with_game(&root, |game, _| {
        game.check_settings_refresh();
        game.check_avatar_reads();
        game.check_aura_lookups();
        game.check_offline_reads();
    });
    with_game(&root, |game, _| {
        game.check_cell_players();
        game.check_current_class();
        game.check_added_items();
        game.0
            .publish_for_test(crate::bridge::testing::packet(json!({
                "cmd":"loadInventoryBig","items":[
                    {"ItemID":42,"sType":"Item","sLink":"Potion","bEquip":1,"iQty":1}
                ]
            })));
        let equipped = || game.call("inventory.isEquipped", json!([{"itemId":42}]));
        assert_eq!(equipped(), json!(true));
        game.call("flash.callGameFunction0", json!(["clearConsumable"]));
        assert_eq!(equipped(), json!(false));
    });
    with_game(&root, |game, _| {
        game.check_house_item_stacks();
        game.check_padded_names();
        game.check_available_monsters();
        game.check_enhanced_items();
    });
    with_game(&root, |game, _| {
        game.check_shop_levels();
        game.check_identity_and_outfits();
        game.check_pending_skills();
    });
    with_game(&root, |game, _| {
        game.check_sparse_monsters();
        game.check_skua_reads();
        game.check_sparse_drops();
        game.check_farm_goals();
    });
    with_game(&root, |game, advance| {
        game.check_extras(advance);
    });
    with_game(&root, |game, advance| {
        game.check_frame_effects(advance);
    });
    with_game(&root, |game, advance| {
        game.check_bank_search(advance);
    });
    with_game(&root, |game, advance| {
        game.check_visuals(advance);
        let mounted = game.0.watch_connection_dialog();
        for shown in [true, false, true, false] {
            game.call("flash.callGameFunction", json!(["showDialog", shown]));
            assert_eq!(*mounted.borrow(), shown);
            assert_eq!(
                game.call("flash.getConnMcText", json!([])),
                if shown { "Loading" } else { "null" }
            );
        }
    });
    with_game(&root, |game, advance| {
        game.check_cutscenes(advance);
    });
    with_game(&root, |game, _| game.check_map_retry());
    with_game(&root, |game, advance| {
        game.check_redact(advance);
    });
    with_game(&root, |game, _| {
        game.check_redacted_login();
    });
    with_game(&root, |game, _| {
        game.check_hasted_skill();
        game.check_logged_out_target();
    });

    let root = game_fixture(false);
    with_game(&root, |game, _| {
        game.check_uncategorized_inventory();
        game.check_disconnect();
    });
    fs::remove_dir_all(root).unwrap();
}

const TICK_MS: u32 = 50;
const LOADER: &[u8] = include_bytes!("../../assets/loader.swf");

fn with_game(root: &Path, check: impl FnOnce(&Callbacks, &mut dyn FnMut(u32))) {
    let mut executor = NullExecutor::new();
    let bridge = Session::default();
    let movie = SwfMovie::from_data(LOADER, "file:///mira/loader.swf".into(), None, None).unwrap();
    let player = PlayerBuilder::new()
        .with_movie(movie)
        .with_navigator(Offline(executor.spawner(), root.to_owned()))
        .with_external_interface(Box::new(bridge.clone()))
        .build();
    bridge.attach(&player);
    player.lock().unwrap().set_is_playing(true);
    for _ in 0..12 {
        player.lock().unwrap().run_frame();
        executor.run();
        if bridge.loaded() {
            break;
        }
    }
    assert!(bridge.loaded());
    player
        .lock()
        .unwrap()
        .mutate_with_update_context(|context| {
            for &name in EXPORTS {
                assert!(
                    context.external_interface.get_callback(name).is_some(),
                    "{name}"
                );
            }
        });
    let tick = ruffle_core::FloatDuration::from_std(Duration::from_millis(TICK_MS.into()));
    let mut advance = |ticks| {
        for _ in 0..ticks {
            player.lock().unwrap().tick(tick);
            executor.run();
        }
    };

    check(&Callbacks(&bridge), &mut advance);
}

fn verify_callbacks(game: &Callbacks, advance: &mut dyn FnMut(u32)) {
    game.check_packets();
    game.check_player();
    game.check_inventory();
    game.check_quest_status();
    game.check_settings_restore();
    game.check_combat();
    game.call("settings.setCollisionsEnabled", json!([false]));
    game.set("world.arrSolid", json!([3]));
    advance(2);
    assert_eq!(game.get("world.arrSolid"), json!([]));
    game.call("settings.setCollisionsEnabled", json!([true]));
    assert_eq!(game.get("world.arrSolid"), json!([3]));
}

struct Callbacks<'a>(&'a Session);

impl Callbacks<'_> {
    fn call(&self, name: &'static str, args: Json) -> Json {
        let args = args
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .map(from_json)
            .collect();
        to_json(self.0.call(name, args).unwrap())
    }

    fn json_text(&self, name: &'static str, args: Json) -> Json {
        let text = self.call(name, args);
        serde_json::from_str(text.as_str().unwrap()).unwrap()
    }

    fn history(&self) -> Json {
        self.json_text("flash.callGameFunction0", json!(["drain"]))
    }

    fn get(&self, path: &str) -> Json {
        self.json_text("flash.getGameObject", json!([path]))
    }

    fn set(&self, path: &str, value: Json) {
        self.call("flash.setGameObject", json!([path, value]));
    }

    fn check_map_retry(&self) {
        let pending = || self.0.pending_map_load().unwrap();
        let retry = |load: &str| crate::bridge::world::retry_map_load(self.0, load).unwrap();
        let message = |text| self.set("mcConnDetail.txtDetail.text", json!(text));
        self.call("flash.callGameFunction0", json!(["startMapLoad"]));
        let first = pending().unwrap();
        let mounted = self.0.watch_connection_dialog();
        message("Loading Map... 100%");
        self.set("world.mapLoadInProgress", json!(false));
        assert_eq!(pending().as_deref(), Some(first.as_str()));
        retry(&first);
        assert_eq!(self.history(), json!(["reload"]));
        assert!(mounted.has_changed().unwrap());

        self.set("world.mapLoadInProgress", json!(false));
        message("Loading Map Files... Failed!");
        let second = pending().unwrap();
        retry(&first);
        assert_eq!(self.history(), json!([]));
        retry(&second);
        assert_eq!(self.history(), json!(["reload"]));
        assert_eq!(self.call("auth.isLoggedIn", json!([])), true);

        let third = pending().unwrap();
        message("Connecting to game server...");
        assert_eq!(pending(), None);
        retry(&third);
        message("Loading Map... 100%");
        self.set("sfc.isConnected", json!(false));
        assert_eq!(pending(), None);
        retry(&third);
        self.set("sfc.isConnected", json!(true));
        self.set("world.mapEntered", json!(true));
        assert_eq!(pending(), None);
        retry(&third);
        self.set("world.mapEntered", json!(false));
        self.call("flash.callGameFunction", json!(["showDialog", false]));
        assert_eq!(pending(), None);
        retry(&third);
        assert_eq!(self.history(), json!([]));
    }

    fn check_extras(&self, advance: &mut dyn FnMut(u32)) {
        self.call("flash.callGameFunction0", json!(["setupExtras"]));
        let Session(shared) = self.0;
        let player = shared.player().unwrap();
        for enabled in [true, false, true] {
            for setter in [
                "extras.setCopyMenusEnabled",
                "extras.setPercentagesEnabled",
                "extras.setHideMusicButtonEnabled",
                "extras.setDamageTextEnabled",
                "extras.setAuraTextEnabled",
                "extras.setTimersEnabled",
            ] {
                self.call(setter, json!([enabled]));
            }
            player
                .lock()
                .unwrap()
                .handle_event(ruffle_core::PlayerEvent::FocusLost);
            for (object, event) in [
                ("stage", "enterFrame"),
                ("stage", "exitFrame"),
                ("stage", "added"),
                ("world", "added"),
                ("world.monster", "rightMouseDown"),
                ("sfc", "onExtensionResponse"),
            ] {
                let method = format!("{object}.hasEventListener");
                assert_eq!(
                    self.json_text("flash.callGameFunction", json!([method, event])),
                    enabled,
                    "{object} {event}"
                );
            }
            let reads = self.get("hudReads").as_f64().unwrap();
            advance(10);
            let additional = self.get("hudReads").as_f64().unwrap() - reads;
            assert_eq!(additional > 0.0, enabled, "{additional} HUD reads");
        }

        self.call("extras.setDamageTextEnabled", json!([false]));
        self.call("extras.setAuraTextEnabled", json!([false]));
        self.call("flash.callGameFunction0", json!(["addCombatClips"]));
        assert_eq!(self.get("world.hit.visible"), true);
        assert_eq!(self.get("world.aura.visible"), true);
        self.call("extras.setDamageTextEnabled", json!([true]));
        assert_eq!(self.get("world.hit.visible"), false);
        assert_eq!(self.get("world.aura.visible"), true);
        self.call("extras.setAuraTextEnabled", json!([true]));
        assert_eq!(self.get("world.aura.visible"), false);
        assert_eq!(self.get("world.other.visible"), true);
        self.call("flash.callGameFunction0", json!(["addCombatClips"]));
        assert_eq!(self.get("world.hit.visible"), false);
        assert_eq!(self.get("world.aura.visible"), false);
        assert_eq!(self.get("world.other.visible"), true);
    }

    fn check_server_selection(&self) {
        let select = |name: &str| self.call("auth.connectTo", json!([name]))["status"].clone();
        assert_eq!(select("will"), "not-found");
        self.set("server.iCount", json!(2000));
        assert_eq!(select("Twilly"), "blocked");
        self.set("server.iCount", json!(4));
        self.call("flash.callGameFunction", json!(["account", {"bCCOnly":1}]));
        assert_eq!(select("Twilly"), "blocked");
        assert_eq!(self.history(), json!([]));

        self.call("flash.callGameFunction", json!(["account", {"iAge":20}]));
        assert_eq!(select("tWilly"), "selected");
        assert_eq!(self.history(), json!(["click"]));
        self.set("mcLogin.sl.iList", Json::Null);
        assert_eq!(select("Twilly"), "not-ready");
    }

    fn check_packets(&self) {
        self.call("flash.sendClientPacket", json!(["%xt%move%3%", "str"]));
        self.call(
            "flash.sendClientPacket",
            json!([r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"move"}}}"#, "json"]),
        );
        self.call("flash.sendClientPacket", json!([r#"<msg t="xt"/>"#, "xml"]));
        assert_eq!(
            self.history(),
            json!([
                ["packet", "str", ["move", "3"]],
                ["packet", "json", {"r":-1,"o":{"cmd":"move"}}],
                ["packet", "xml", r#"<msg t="xt"/>"#]
            ])
        );
    }

    fn check_shop_levels(&self) {
        self.call("flash.callGameFunction0", json!(["stockShop"]));
        let blade = json!([{"itemId": 30}]);
        assert_eq!(self.call("shops.canBuyItem", blade.clone()), true);
        assert_eq!(self.call("shops.buy", blade.clone()), true);
        assert_eq!(
            self.history(),
            json!([["xt", "zm", "buyItem", [30, 5, 31], "str", 1]])
        );

        self.set("world.shopinfo.items.0.sType", json!("Enhancement"));
        assert_eq!(self.call("shops.canEnhance", blade.clone()), false);
        self.set("world.myAvatar.objData.intLevel", json!(50));
        assert_eq!(self.call("shops.canEnhance", blade), true);
    }

    fn check_identity_and_outfits(&self) {
        self.set(
            "world.myAvatar.objData",
            json!({
                "strUsername":"Hero", "strClassName":"Mage", "intLevel":42, "eqp":{"ba":123},
                "guild":{"Name":"Guild","Rank":2}
            }),
        );
        assert_eq!(
            self.call("player.getData", json!([])),
            json!({
                "strUsername":"Hero", "strClassName":"Mage", "intLevel":42.0, "guild":{"Name":"Guild"}
            })
        );
        self.set(
            "world.objInfo.customs",
            json!({"loadouts":{"Boss":{"Weapon":123}, "Empty":null}}),
        );
        assert_eq!(self.call("outfits.getNames", json!([])), json!(["Boss"]));
        assert_eq!(self.call("outfits.get", json!(["Boss"]))["Weapon"], 123.0);
    }

    fn check_pending_skills(&self) {
        self.set("world.actions", json!({}));
        assert_eq!(
            self.call("combat.getSkillCooldownRemaining", json!([1])),
            0.0
        );
        assert_eq!(
            self.call("combat.useSkill", json!(["1", null, true])),
            false
        );
        assert_eq!(self.history(), json!([]));
    }

    fn check_player(&self) {
        for connected in [false, true] {
            self.set("sfc.isConnected", json!(connected));
            assert_eq!(self.call("auth.isLoggedIn", json!([])), connected);
            assert_eq!(
                self.call("skua.isLoggedIn", json!([])),
                connected.to_string()
            );
        }
        assert_eq!(self.call("skua.isPlayerLoaded", json!([])), true);
        assert_eq!(self.call("skua.isKicked", json!([])), "false");
        self.call("skua.walkTo", json!([5, 6, 0]));
        self.call("skua.walkTo", json!([7, 8, 8]));
        assert_eq!(
            self.history(),
            json!([
                ["walk", 5, 6, 0],
                ["move", 5, 6, 0],
                ["walk", 7, 8, 13],
                ["move", 7, 8, 13]
            ])
        );
    }

    fn check_avatar_reads(&self) {
        self.set("world.myAvatar.dataLeaf.intState", json!(0));
        assert_eq!(self.call("player.getAvatarState", json!([])), 0.0);
        assert_eq!(self.call("player.isAlive", json!([])), false);
        assert_eq!(self.call("skua.restReady", json!([])), true);
        self.set("world.myAvatar.dataLeaf.intState", json!(2));
        assert_eq!(self.call("player.isAlive", json!([])), true);
        self.set("world.myAvatar.dataLeaf.intHP", json!(0));
        assert_eq!(self.call("player.isAlive", json!([])), false);
        self.set("world.myAvatar.dataLeaf.intHPMax", json!(0));
        assert_eq!(self.call("player.isFullyRested", json!([])), false);
        self.set("world.myAvatar.dataLeaf.intHPMax", json!(50));
        self.set("world.myAvatar.dataLeaf.intMPMax", json!(25));
        assert_eq!(self.call("player.isFullyRested", json!([])), false);
        self.set("world.myAvatar.objData.intMP", json!("25"));
        assert_eq!(self.call("skua.restReady", json!([])), false);
        self.set("world.myAvatar.dataLeaf.intHP", json!(50));
        assert_eq!(self.call("player.isFullyRested", json!([])), false);
        assert_eq!(self.call("skua.restReady", json!([])), true);
        self.set("world.myAvatar.dataLeaf.intMP", json!(25));
        assert_eq!(self.call("player.isFullyRested", json!([])), true);
        self.set("world.myAvatar.objData.intMP", json!(24));
        assert_eq!(self.call("skua.restReady", json!([])), false);
        self.set("world.myAvatar.objData.intMP", json!(" 25 "));
        assert_eq!(self.call("skua.restReady", json!([])), Json::Null);
        self.set("world.curRoom", json!(42));
        self.set("world.strAreaName", json!("town-15"));
        assert_eq!(self.call("world.getAreaId", json!([])), 42.0);
        assert_eq!(self.call("world.getAreaName", json!([])), "town-15");

        let class = json!([{"itemId": 8}]);
        self.set(
            "world.myAvatar.items",
            json!([
                {"ItemID":8,"sName":"Mage","sType":"Class","iQty":1200,"bEquip":1},
                {"ItemID":9,"sName":"Ore","iQty":3.5}
            ]),
        );
        self.set("world.myAvatar.tempitems", json!([{"ItemID":8,"iQty":4}]));
        self.set("world.myAvatar.houseitems", json!([{"ItemID":8,"iQty":2}]));
        for (points, rank) in [(0.0, 1.0), (1200.0, 2.0)] {
            self.set("world.myAvatar.items.0.iQty", json!(points));
            assert_eq!(self.call("inventory.getQuantity", class.clone()), 1.0);
            assert_eq!(self.call("items.locate", class.clone())["inventory"], 1.0);
            let row = self.call("inventory.getItem", class.clone());
            assert_eq!(row["quantity"], 1.0);
            assert_eq!(row["classPoints"], points);
            assert_eq!(row["classRank"], rank);
        }
        assert_eq!(self.call("inventory.hasItem", class.clone()), true);
        assert_eq!(
            self.call("inventory.hasItem", json!([{"itemId":10}])),
            false
        );
        assert_eq!(self.call("inventory.isEquipped", class.clone()), true);
        assert_eq!(self.call("outfits.isEquipped", json!([[8, 9]])), false);
        self.set("world.myAvatar.items.1.bEquip", json!(1));
        assert_eq!(self.call("outfits.isEquipped", json!([[8, 9]])), true);
        assert_eq!(self.call("outfits.isEquipped", json!([[8, 10]])), false);
        assert_eq!(
            self.call("inventory.getQuantity", json!([{"name":"oRE"}])),
            0.0
        );
        assert_eq!(
            self.call("skua.hasItem", json!(["Mage", 2000, false])),
            true
        );
        assert_eq!(self.call("tempInventory.getQuantity", class.clone()), 4.0);
        assert_eq!(self.call("house.getQuantity", class), 2.0);

        assert_eq!(
            self.call("inventory.getAvailableSlots", json!(["misc"])),
            0.0
        );
        self.set("world.myAvatar.objData.iBagSlots", json!(8));
        assert_eq!(
            self.call("inventory.getAvailableSlots", json!(["bag"])),
            6.0
        );
        assert_eq!(
            self.call("inventory.getAvailableSlots", json!(["misc"])),
            5.0
        );
        self.set("world.myAvatar.objData.iBankSlots", json!(20));
        self.set("world.myAvatar.iBankCount", json!(9));
        assert_eq!(self.call("bank.getAvailableSlots", json!([])), 11.0);
        self.set("world.myAvatar.objData.iHouseSlots", json!(6));
        assert_eq!(self.call("house.getAvailableSlots", json!([])), 5.0);
    }

    fn check_aura_lookups(&self) {
        self.set(
            "world.myAvatar.dataLeaf.hudAuras",
            json!({
                "WARD":{"n":7,"seq":12,"end":0},
                "Ward":{"n":3,"seq":2,"end":0,"persist":true,"icon":"hat","dur":6},
                "Burn":{"n":1,"seq":1,"end":1},
                "Élan":{"n":2,"seq":13,"end":0},
                " Frost ":{"n":1,"seq":14,"end":0},
                "Empty":null
            }),
        );
        self.set(
            "world.myAvatar.dataLeaf.auras",
            json!([
                {"nam":"WARD","val":9}, {"nam":"Ward","val":2.5,"cat":"buff"},
                {"nam":"Ward","val":1}, {"nam":"Hidden","val":6}
            ]),
        );
        let rows = self.call("player.getAuras", json!([]));
        let ward = self.call("player.getAura", json!(["ward"]));
        assert_eq!(ward, rows[1]);
        assert_eq!(ward["name"], "Ward");
        assert_eq!(ward["value"], 2.5);
        assert_eq!(self.call("player.hasAura", json!(["ward"])), true);
        assert_eq!(self.call("player.hasAura", json!(["burn"])), true);
        assert!(self.call("player.getAura", json!(["burn"]))["expiresAt"].is_number());
        assert_eq!(self.call("player.hasAura", json!(["ÉLAN"])), true);
        assert_eq!(self.call("player.getAura", json!(["éLAN"]))["name"], "Élan");
        assert_eq!(self.call("player.hasAura", json!(["frost"])), true);
        assert_eq!(
            self.call("player.getAura", json!(["Frost"]))["name"],
            " Frost "
        );
        for missing in [" ward", "empty", "hidden", "elan", ""] {
            assert_eq!(self.call("player.hasAura", json!([missing])), false);
            assert_eq!(self.call("player.getAura", json!([missing])), Json::Null);
        }

        let Session(shared) = self.0;
        let player = shared.player().unwrap();
        player
            .lock()
            .unwrap()
            .mutate_with_update_context(|context| {
                context.start_time -= Duration::from_secs(11);
                let mut lookup = |name: &str, aura: &'static str| {
                    let callback = context.external_interface.get_callback(name).unwrap();
                    to_json(callback.call_result(context, name, [aura.into()]).unwrap())
                };
                assert_eq!(lookup("player.hasAura", "burn"), false);
                assert_eq!(lookup("player.getAura", "burn"), Json::Null);
                assert_eq!(lookup("player.getAura", "ward"), ward);
            });
    }

    fn check_offline_reads(&self) {
        self.set("sfc.isConnected", json!(false));
        for missing in [
            None,
            Some("world.myAvatar.objData"),
            Some("world.myAvatar"),
            Some("world"),
        ] {
            if let Some(field) = missing {
                self.set(field, Json::Null);
                self.set("sfc.isConnected", json!(true));
            }
            for callback in [
                "player.getHp",
                "player.getUserId",
                "house.getAvailableSlots",
                "bank.getAvailableSlots",
                "world.getAreaId",
            ] {
                assert_eq!(self.call(callback, json!([])), 0.0, "{callback}");
            }
            for callback in [
                "player.getMap",
                "player.getAvatarState",
                "player.isFullyRested",
                "player.getPosition",
                "player.getClassName",
                "world.getAreaName",
                "combat.getTarget",
                "shops.getShop",
            ] {
                assert_eq!(self.call(callback, json!([])), Json::Null, "{callback}");
            }
            for callback in [
                "player.getAuras",
                "outfits.getNames",
                "inventory.getItems",
                "house.getItems",
                "tempInventory.getItems",
                "players.getAll",
                "quests.getAccepted",
                "drops.getItems",
                "world.getMonsters",
            ] {
                assert_eq!(self.call(callback, json!([])), json!([]), "{callback}");
            }
            assert_eq!(self.call("player.isAlive", json!([])), false);
            assert_eq!(self.call("player.hasAura", json!(["ward"])), false);
            assert_eq!(self.call("player.getAura", json!(["ward"])), Json::Null);
            assert_eq!(
                self.call("combat.getSkillCooldownRemaining", json!([1])),
                0.0
            );
            assert_eq!(
                self.call("quests.getEligibility", json!([[42, 57]])),
                json!([])
            );
            assert_eq!(self.call("quests.accept", json!([42])), false);
            assert_eq!(
                self.call("inventory.getQuantity", json!([{"itemId":8}])),
                0.0
            );
            assert_eq!(
                self.call("inventory.getAvailableSlots", json!(["bag"])),
                0.0
            );
        }
    }

    fn check_cell_players(&self) {
        let players = || self.json_text("skua.cellPlayers", json!([]));
        let guest = json!({"uoName":"Guest", "entID":4, "strFrame":"enter", "strPad":"Left",
            "intHP":87,"intHPMax":120,"intMP":44,"intLevel":42,"intState":2,"afk":false,
            "tx":1.5,"ty":11,"sta":{"$STR":9,"$tha":0.125}});
        self.set("world.uoTree.guest", guest.clone());
        assert_eq!(self.call("player.goToPlayer", json!(["Guest"])), "enter");
        assert_eq!(self.call("player.goToPlayer", json!(["Away"])), Json::Null);
        assert_eq!(self.call("player.goToPlayer", json!(["Hero"])), Json::Null);
        assert_eq!(
            self.history(),
            json!([["goto", "Guest"], ["goto", "Away"], ["goto", "Hero"]])
        );
        assert_eq!(
            players(),
            json!([{"strFrame":"Enter","intHP":50,"intMP":20,"sta":{"$tha":0,"$cmc":1}}])
        );
        self.set("world.strFrame", json!("enter"));
        assert_eq!(players(), json!([guest]));
        self.set("world.strFrame", json!("Elsewhere"));
        assert_eq!(players(), json!([]));
        self.set("world.uoTree.guest", Json::Null);
        assert_eq!(players(), json!([null]));
        self.set("world.uoTree", Json::Null);
        assert_eq!(players(), Json::Null);
    }

    fn check_current_class(&self) {
        let class = "skua.currentClassCandidates";
        let item = json!({"sType":"cLaSs","bEquip":"TrUe","ItemID":5,"CharItemID":23,"iQty":0,"EnhPatternID":9});
        self.set(
            "world.myAvatar.items",
            json!([
                null, {"sType":"Sword","bEquip":1,"EnhPatternID":null}, {"sType":"Class","bEquip":"0"},
                item, {"sType":"Class","bEquip":1,"ItemID":6}
            ]),
        );
        for state in [0, 3] {
            self.set("world.myAvatar.dataLeaf.intState", json!(state));
            assert_eq!(self.call(class, json!([])), Json::Null);
        }
        for state in [1, 2] {
            self.set("world.myAvatar.dataLeaf.intState", json!(state));
            assert_eq!(self.json_text(class, json!([])), json!([item]));
        }
        self.set("sfc.isConnected", json!(false));
        assert_eq!(self.call(class, json!([])), Json::Null);
        self.set("sfc.isConnected", json!(true));
        self.set(
            "world.myAvatar.items",
            json!([{"sType":"Class","bEquip":" 1 "}]),
        );
        assert_eq!(self.call(class, json!([])), Json::Null);
        let unusual = json!([
            {"sType":"Sword,Axe","bEquip":true},
            {"sType":" +014 ","bEquip":"1"},
            item
        ]);
        self.set("world.myAvatar.items", unusual.clone());
        assert_eq!(self.json_text(class, json!([])), unusual);
        self.set("world.myAvatar.objData", Json::Null);
        assert_eq!(self.call(class, json!([])), Json::Null);
    }

    fn check_added_items(&self) {
        let find = || self.json_text("skua.findAddedItem", json!([7]));
        let bag = json!([{"ItemID":7,"CharItemID":11},{"ItemID":"7","CharItemID":12}]);
        let temp = json!([{"ItemID":7,"bTemp":1}]);
        let bank = json!([{"ItemID":7,"iQty":4}]);
        self.set("world.myAvatar.items", bag.clone());
        self.set("world.myAvatar.tempitems", temp.clone());
        self.set("world.bankinfo", json!({"items":bank}));
        assert_eq!(find(), json!({"inventory":bag}));
        self.set("world.myAvatar.items", json!([{"ItemID":1}]));
        assert_eq!(find(), json!({"temporary":temp}));
        self.set("world.myAvatar.tempitems", Json::Null);
        assert_eq!(find(), json!({"bank":bank}));
        self.set("world.bankinfo", Json::Null);
        assert_eq!(find(), json!({"bank":[]}));
    }

    fn check_house_item_stacks(&self) {
        let path = "world.myAvatar.houseitems";
        let first = json!({"ItemID":"7","sName":"Chair","iQty":0,"sType":"House"});
        let padded = json!({"ItemID":8,"sName":"\tCHAIR\u{a0}","iQty":"1","sType":"House"});
        let other = json!({"ItemID":9,"sName":"Chair Cover","iQty":3});
        self.set(
            path,
            json!([
                first,
                padded,
                other,
                {"sName":"Mage","iQty":0,"sType":" +014 "}
            ]),
        );
        let stacks = |name: &str| self.json_text("skua.houseItemStacks", json!([name]));
        assert_eq!(
            stacks("chair"),
            json!([{"iQty":0,"sType":"House"},{"iQty":"1","sType":"House"}])
        );
        assert_eq!(stacks(" chair "), json!([]));
        assert_eq!(stacks("mage"), json!([{"iQty":0,"sType":" +014 "}]));
        assert_eq!(
            self.json_text("skua.findItemsByName", json!([path, "Chair"])),
            json!([first, padded, other])
        );
        self.set(path, Json::Null);
        assert_eq!(stacks("chair"), json!([]));
    }

    fn check_padded_names(&self) {
        let gem = json!({"ItemID":1, "sName":" Gem ", "iQty":2});
        let marked = json!({"ItemID":2, "sName":"\u{feff}Ore", "iQty":5});
        self.set("world.myAvatar.items", json!([gem, marked]));
        self.set("world.shopinfo.items", json!([gem]));
        let good = json!({"FactionID":2, "sName":" Good ", "iRank":3});
        self.set("world.myAvatar.factions", json!([good]));
        self.set("world.invTree.2.sName", json!(" Ore "));
        self.set("cDropsUI", Json::Null);
        self.set("server.sName", json!(" Twilly "));
        for name in ["Gem", "gEM"] {
            let query = json!([{ "name": name }]);
            assert_eq!(self.call("inventory.getQuantity", query.clone()), 2.0);
            assert_eq!(self.call("shops.getItem", query)["itemId"], 1.0);
        }
        for (name, quantity) in [("Ge", 0.0), ("\u{feff}Ore", 5.0)] {
            let query = json!([{ "name": name }]);
            assert_eq!(self.call("inventory.getQuantity", query), quantity);
        }
        assert_eq!(self.call("player.getFactionRank", json!(["good"])), 3.0);
        assert_eq!(
            self.call("drops.contains", json!([{ "name": "Ore" }, 3])),
            true
        );
        assert_eq!(
            self.call("auth.connectTo", json!(["Twilly"]))["status"],
            "selected"
        );
    }

    fn check_skua_jumps(&self, advance: &mut dyn FnMut(u32)) {
        for (args, client_only) in [
            (json!(["r2", "Right"]), false),
            (json!(["r2", "Right", true, true]), true),
        ] {
            self.call("flash.callGameFunction0", json!(["enterMap"]));
            assert_eq!(self.call("skua.jumpCorrectRoom", args), Json::Null);
            assert_eq!(
                self.history(),
                json!([["jump", "r2", "Right", client_only]])
            );
            advance(2);
            self.set("world.map.Right", json!({"x":813,"y":310}));
            advance(2_200 / TICK_MS);
            assert_eq!(self.history(), json!([]));
            assert_eq!(
                self.call("player.getPosition", json!([])),
                json!([480.0, 275.0])
            );
        }

        self.call("skua.jumpCorrectRoom", json!(["r2", "None"]));
        advance(2_200 / TICK_MS);
        assert_eq!(self.history(), json!([["jump", "r2", "None", false]]));

        for (name, args, client_only) in [
            (
                "skua.jumpCorrectRoom",
                json!(["r3", "Right", false, true]),
                true,
            ),
            ("player.jump", json!(["r3", "Right"]), false),
        ] {
            self.call("flash.callGameFunction0", json!(["enterMap"]));
            self.call("skua.jumpCorrectRoom", json!(["r2", "Left"]));
            self.call(name, args);
            assert_eq!(
                self.history(),
                json!([
                    ["jump", "r2", "Left", false],
                    ["jump", "r3", "Right", client_only]
                ])
            );
            self.set("world.map.Left", json!({"x":147,"y":310}));
            self.set("world.map.Right", json!({"x":813,"y":310}));
            advance(2_200 / TICK_MS);
            assert_eq!(self.history(), json!([]));
        }
    }

    fn check_uncategorized_inventory(&self) {
        assert_eq!(self.call("skua.hasInventoryCategories", json!([])), "false");
        assert_eq!(self.call("skua.inventoryMiscSlots", json!([])), 0.0);
        self.set("world.myAvatar.objData.iBagSlots", json!(1));
        self.set(
            "world.myAvatar.items",
            json!([{"ItemID":1,"iQty":3,"iStk":3}]),
        );
        let item = r#"{"ItemID":1,"iStk":3}"#;
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item])),
            "false"
        );
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item, 1, false, item])),
            "true"
        );
        self.set("world.myAvatar.items.0.iQty", json!(2));
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item])),
            "true"
        );
    }

    fn check_classic_drop_names(&self) {
        self.set("litePreference.data.bCustomDrops", json!(false));
        self.call(
            "flash.callGameFunction0",
            json!(["ui.dropStack.removeChildren"]),
        );
        for label in ["Axe of Xeno", "Axe of Xeno x12"] {
            self.call("flash.callGameFunction", json!(["addDrop", label]));
            self.call("skua.rejectExcept", json!(["axe of xeno"]));
            assert_eq!(self.history(), json!([]));
            self.call("skua.rejectExcept", json!(["axe of"]));
            assert_eq!(self.history(), json!([format!("click {label}")]));
        }
    }

    fn check_sparse_drops(&self) {
        self.set("litePreference.data.bCustomDrops", json!(true));
        self.set("cDropsUI.itemCount", json!({"12": 2}));
        self.set("cDropsUI.invTree.2.dID", json!(12));
        let contains = |selector: Json, quantity: i32| {
            self.call("drops.contains", json!([selector, quantity]))
        };
        for (path, value) in [
            ("cDropsUI.invTree.length", json!(4)),
            ("cDropsUI.invTree.3", Json::Null),
        ] {
            self.set(path, value);
            let before = self.get("cDropsUI.invTree");
            assert_eq!(contains(json!({"name": "kEy"}), 2), true);
            assert_eq!(contains(json!({"itemId": 3}), 2), true);
            assert_eq!(contains(json!({"itemId": 3}), 3), false);
            assert_eq!(contains(json!({"name": "missing"}), 1), false);
            assert_eq!(self.call("skua.rejectExcept", json!(["key"])), "false");
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.get("cDropsUI.invTree"), before);
        }
        self.set("cDropsUI.invTree.2.sName", json!(" Key "));
        assert_eq!(contains(json!({"name": "key"}), 1), true);
        // The first custom row has no count. Only the last Key stack qualifies.
        self.set(
            "cDropsUI.invTree.1",
            json!({"ItemID":3, "sName":"Key", "dID":11}),
        );
        self.set("cDropsUI.itemCount.11", json!(1));
        assert_eq!(contains(Json::Null, 2), true);
        assert_eq!(contains(json!({"name": "key"}), 2), true);
        assert_eq!(contains(json!({"itemId": 3}), 3), false);
        assert_eq!(contains(json!({"name": "Ore"}), 3), true);
        self.set("cDropsUI", Json::Null);
        assert_eq!(contains(json!({"name": "Key"}), 1), false);
        assert_eq!(contains(json!({"name": "ORE"}), 3), true);
        assert_eq!(contains(json!({"name": "*"}), 1), false);
        assert_eq!(contains(Json::Null, 1), true);
        self.set("sfc.isConnected", json!(false));
        assert_eq!(contains(Json::Null, 1), false);
        self.set("sfc.isConnected", json!(true));
        self.call(
            "flash.callGameFunction0",
            json!(["ui.dropStack.removeChildren"]),
        );
        assert_eq!(contains(Json::Null, 1), false);
    }

    fn check_farm_goals(&self) {
        let held = |name: &str, quantity: i32, temporary: bool| {
            self.call("skua.hasItem", json!([name, quantity, temporary]))
        };
        for (bag, temporary) in [("items", false), ("tempitems", true)] {
            let path = format!("world.myAvatar.{bag}");
            self.set(
                &path,
                json!([
                    {"ItemID":1,"sName":"Ore","EnhPatternID":null},
                    {"ItemID":2,"sName":"Gem","iQty":2},
                    null, 1, true, "Gem",
                    {"ItemID":3,"sName":"\t gEM\u{a0}","iQty":"4"},
                    {"ItemID":4,"sName":"Gemstone","iQty":99},
                    {"ItemID":5,"sName":"Mage","sType":" cLaSs ","iQty":0}
                ]),
            );
            assert_eq!(held("gem", 4, temporary), true);
            assert_eq!(held("gem", 4, !temporary), false);
            assert_eq!(held("Gem", 5, temporary), false);
            assert_eq!(held(" Gem", 2, temporary), false);
            assert_eq!(held("mage", 99, temporary), true);
            assert_eq!(held("Missing", -1, temporary), false);
            self.set(&format!("{path}.1.iQty"), json!(5));
            assert_eq!(held("gem", 5, temporary), true);
            self.set(&path, Json::Null);
            assert_eq!(held("gem", 4, temporary), false);
        }
        for path in ["world.myAvatar", "world"] {
            self.set(path, Json::Null);
            assert_eq!(held("gem", 4, false), false);
            assert_eq!(held("gem", 4, true), false);
        }
    }

    fn check_enhanced_items(&self) {
        let gear = |id: i32, slot: &str, level: i32, proc_id: i32| json!({"ItemID":id, "sES":slot, "EnhID":1, "EnhLvl":level, "EnhPatternID":9, "ProcID":proc_id});
        self.set(
            "world.myAvatar.items",
            json!([
                gear(1, "Weapon", 80, 0),
                gear(2, "Weapon", 100, 0),
                gear(3, "he", 100, 0),
                gear(4, "Weapon", 110, 2),
            ]),
        );
        let best = |wanted: Json| self.call("inventory.bestEnhancedItem", json!([wanted]));
        let lucky = json!({"patternId":9, "procId":0});
        assert_eq!(best(json!({"Weapon":lucky, "he":lucky})), 2.0);
        assert_eq!(best(json!({"he":lucky})), 3.0);
        assert_eq!(best(json!({"Weapon":{"patternId":9,"procId":2}})), 4.0);
        assert_eq!(best(json!({"he":{"patternId":25,"procId":0}})), 0.0);
        self.set("world.myAvatar.items.1.EnhID", json!("1"));
        assert_eq!(best(json!({"Weapon":lucky})), 1.0);
    }

    fn check_inventory(&self) {
        assert_eq!(self.call("skua.rejectExcept", json!(["gem"])), "true");
        assert_eq!(self.history(), json!(["click Ore x3"]));
        self.set("litePreference.data.bCustomDrops", json!(true));
        assert_eq!(self.call("skua.rejectExcept", json!(["key"])), "true");
        assert_eq!(self.history(), json!(["decline Gem", "decline Ore"]));
        assert_eq!(
            self.get("cDropsUI.invTree"),
            json!([{"ItemID":3,"sName":"Key"}])
        );
        self.set("cDropsUI", Json::Null);
        assert_eq!(self.call("skua.rejectExcept", json!([""])), "false");
        assert_eq!(self.history(), json!([]));
        assert_eq!(self.call("skua.hasInventoryCategories", json!([])), "true");
        assert_eq!(self.call("skua.inventoryBagUsedSlots", json!([])), 2.0);
        assert_eq!(self.call("skua.inventoryMiscSlots", json!([])), 7.0);
        assert_eq!(self.call("skua.inventoryMiscUsedSlots", json!([])), 3.0);
        assert_eq!(self.call("skua.isFavoriteItem", json!([1])), "true");
        let item = r#"{"sType":"Item"}"#;
        assert_eq!(self.call("skua.inventoryPool", json!([item])), "misc");
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item])),
            "false"
        );
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item, 3, true])),
            "true"
        );
        assert_eq!(
            self.call("skua.inventoryHasSpaceFor", json!([item, 1, false, item])),
            "true"
        );
        let items = "world.myAvatar.items";
        let gem = json!([{"sName":"Gem","ItemID":1}]);
        assert_eq!(
            self.json_text("skua.findItemsByName", json!([items, "eM"])),
            gem
        );
        assert_eq!(self.json_text("skua.findItemsById", json!([items, 1])), gem);
        assert_eq!(
            self.json_text("skua.getUnmetPurchaseRequirements", json!([14, 21, 4])),
            json!(["Missing 5 x Ore in inventory."])
        );
        self.set("world.shopinfo.items.1.iQSvalue", json!(5));
        self.set("world.shopinfo.items.1.iQSindex", Json::Null);
        assert_eq!(
            self.json_text("skua.getUnmetPurchaseRequirements", json!([14, 21, 4])),
            json!(["Missing 5 x Ore in inventory."])
        );
        assert_eq!(self.history(), json!([]));
        self.set("world.shopinfo.items.1.iQSindex", json!(0));
        assert_eq!(
            self.json_text("skua.getUnmetPurchaseRequirements", json!([14, 21, 4])),
            json!([
                "Quest requirement not met.",
                "Missing 5 x Ore in inventory."
            ])
        );
        assert_eq!(self.history(), json!([["quest", 0]]));
    }

    fn check_quest_status(&self) {
        let daily = self.call("quests.get", json!([42]));
        assert_eq!(daily["status"], "waitingForReset");
        assert_eq!(
            self.call("quests.getHistory", json!([42]))["onCooldown"],
            true
        );
        self.set("world.questTree.42.status", json!(1));
        assert_eq!(
            self.call("quests.getAccepted", json!([]))[0]["status"],
            "inProgress"
        );
    }

    fn check_settings_refresh(&self) {
        self.set("world.map", json!({"currentScene":{"labels":[]}}));
        self.call("flash.callGameFunction0", json!(["startForegroundLoad"]));
        let refresh = || self.call("settings.refresh", json!([true, 20, true, true]));
        self.set("world.mapLoadInProgress", json!(true));
        refresh();
        assert_eq!(self.get("world.WALKSPEED"), 13);
        assert_eq!(self.get("world.actions.active.1.range"), 15);
        assert_eq!(self.get("world.myAvatar.target.pMC.x"), 45);
        assert_eq!(self.history(), json!([]));
        self.set("world.mapLoadInProgress", json!(false));
        refresh();
        assert_eq!(self.get("world.WALKSPEED"), 20);
        assert_eq!(self.get("world.actions.active.1.range"), 20000);
        assert_eq!(self.get("world.myAvatar.target.pMC.x"), 12);
        assert_eq!(self.history(), json!([["provoke"]]));
    }

    fn check_settings_restore(&self) {
        self.call("skua.disableDeathAd", json!([true]));
        assert_eq!(self.get("userPreference.data.bDeathAd"), false);
        self.call("settings.setInfiniteRange", json!([true]));
        assert_eq!(self.get("world.actions.active.1.range"), 20000);
        self.set("world.actions.active.2.range", json!(30));
        self.call("settings.setInfiniteRange", json!([false]));
        assert_eq!(self.get("world.actions.active.1.range"), 15);
        assert_eq!(self.get("world.actions.active.2.range"), 30);

        self.set(
            "world.avatars.4.pMC",
            json!({"mcChar":{"visible":true}, "pname":{"visible":true}}),
        );
        self.set("litePreference.data.bHidePlayers", json!(false));
        self.call("settings.setOtherPlayersVisible", json!([false]));
        assert_eq!(self.get("world.avatars.4.pMC.pname.visible"), false);
        assert_eq!(self.get("litePreference.data.bHidePlayers"), false);
        self.set(
            "litePreference.data",
            json!({"bHidePlayers":true,"dOptions":{"showNames":true}}),
        );
        self.call("settings.setOtherPlayersVisible", json!([true]));
        assert_eq!(self.get("world.avatars.4.pMC.pname.visible"), true);
        assert_eq!(self.get("world.avatars.4.pMC.mcChar.visible"), false);
        assert_eq!(self.get("litePreference.data.bHidePlayers"), true);
    }

    fn check_combat(&self) {
        let rat = json!({"MonID":52,"MonMapID":9,"strMonName":"Rat","extra":"obj","intHP":90,"intHPMax":100,"intState":1});
        assert_eq!(self.call("skua.hasTarget", json!([])), true);
        assert_eq!(self.json_text("skua.getTargetMonster", json!([])), rat);
        self.check_auras();
        self.call("skua.untargetSelf", json!([]));
        assert_eq!(self.call("skua.attackPlayer", json!(["Guest"])), "true");
        assert_eq!(self.history(), json!(["player", ["approach"]]));
        assert_eq!(self.call("skua.globalCooldownRemaining", json!([])), "0");
        assert_eq!(
            self.call("combat.getSkillCooldownRemaining", json!([1])),
            0.0
        );
        assert_eq!(self.call("combat.useSkill", json!(["1", null, true])), true);
        self.check_skill_readiness();
        self.check_magnets();
        self.set("world.myAvatar.target", Json::Null);
        assert_eq!(self.call("skua.getTargetMonster", json!([])), "{}");
        assert_eq!(self.history(), json!([["cast", 1], ["cancel"]]));
        assert_eq!(self.call("skua.canUseSkill", json!([2])), "false");
        assert_eq!(self.call("skua.canUseSkill", json!([2, true])), "true");
        assert_eq!(
            self.call("skua.GetAurasValue", json!(["Target", "Weak"])),
            442.0
        );
    }

    fn check_magnets(&self) {
        let position = "world.myAvatar.target.pMC";
        let here = json!({"x":12,"y":20});
        let away = json!({"x":45,"y":55});
        for (kind, expected) in [("monster", &here), ("player", &away)] {
            self.set("world.myAvatar.target", json!({"npcType":kind, "pMC":away}));
            self.call("settings.enemyMagnet", json!([]));
            assert_eq!(&self.get(position), expected);
        }
    }

    fn check_available_monsters(&self) {
        let monster = |id: f64, name: &str, state: i32| {
            json!({"pMC":{}, "objData":{"strMonName":name, "MonID":52, "MonMapID":id as i32},
                "dataLeaf":{"strFrame":"ENTER", "MonMapID":id, "intState":state}})
        };
        self.set(
            "world.monsters",
            json!([
                monster(1.5, "Rat", 1),
                monster(2.0, "Rat", 0),
                monster(3.0, " Rat ", 1),
                monster(4.0, "Rat", 1),
            ]),
        );
        let available = |first: Json| self.call("world.getAvailableMonstersHere", json!([first]));
        assert_eq!(available(json!("rat")), 3.0);
        assert_eq!(available(json!("*")), 3.0);
        assert_eq!(available(json!(4)), 4.0);
        assert_eq!(available(json!(52)), json!([]));
        let hunt =
            |query: Json, here: Json| self.call("world.getMonsters", json!([null, query, here]));
        let local = hunt(json!("rat"), json!("ENTER"));
        assert_eq!(local.as_array().unwrap().len(), 3);
        assert_eq!(local[2]["monMapId"], 3.0);
        assert_eq!(hunt(json!("rat"), Json::Null).as_array().unwrap().len(), 4);
        assert_eq!(hunt(json!(4), json!("ENTER"))[0]["monMapId"], 4.0);
        self.set("world.monsters.2.objData.strMonName", json!("Zhenzhu Shé"));
        assert_eq!(hunt(json!("rat"), json!("ENTER"))[3]["monMapId"], 4.0);
        assert_eq!(
            available(json!("rat")),
            json!([
                {"monMapId":3.0,"name":"Zhenzhu Shé"}, {"monMapId":4.0,"name":"Rat"}
            ])
        );
        assert_eq!(available(Json::Null).as_array().unwrap().len(), 3);

        let ids = |first: bool| self.call("world.getAvailableMonsterMapIds", json!([first]));
        assert_eq!(ids(true), json!([]));
        self.set("world.strFrame", json!("ENTER"));
        assert_eq!(ids(true), json!([3.0]));
        assert_eq!(ids(false), json!([3.0, 4.0]));
        self.set("world.monsters.2.objData.strMonName", json!("Rat"));
        self.set("world.monsters.2.dataLeaf.intHP", json!(0));
        let local = hunt(json!("rat"), json!("ENTER"));
        assert_eq!(local[2]["state"], 0.0);
        assert_eq!(local[2]["available"], false);
        assert_eq!(local[3]["monMapId"], 4.0);
        assert_eq!(available(json!("rat")), 4.0);
        assert_eq!(ids(false), json!([4.0]));
    }

    fn check_sparse_monsters(&self) {
        let leaf = json!({"strFrame":"Enter","intHP":1,"intState":1});
        self.set("world.monsters.1", Json::Null);
        self.set(
            "world.monsters.2",
            json!({"pMC":{},"dataLeaf":leaf,"objData":null}),
        );
        self.set(
            "world.monsters.3",
            json!({
                "pMC":{}, "dataLeaf":leaf, "objData":{"MonID":52,"MonMapID":8}
            }),
        );
        let before = self.get("world.monsters");
        let rat = self.json_text("skua.getTargetMonster", json!([]));
        for name in ["skua.availableMonsters", "skua.getMonsters"] {
            assert_eq!(self.json_text(name, json!([])), json!([rat]));
        }
        let spawned = |query: Json| self.call("skua.monsterSpawnReady", json!([query]));
        assert_eq!(spawned(json!(8)), true);
        self.set("world.myAvatar.dataLeaf.intState", json!(1));
        for query in [json!(null), json!("rat"), json!(52), json!(9)] {
            assert_eq!(spawned(query), true);
        }
        assert_eq!(spawned(json!(8)), false);
        assert_eq!(spawned(json!("*")), false);
        assert_eq!(
            self.json_text("skua.GetMonsterAuraByName", json!(["rat"])),
            json!([{"nam":"Weak","val":4}])
        );
        assert_eq!(self.get("world.monsters"), before);
        self.set("world.monsters.0.dataLeaf.intHP", json!(0));
        assert_eq!(spawned(json!("rat")), false);
        self.set(
            "world.monsters.0.dataLeaf.intHP",
            before[0]["dataLeaf"]["intHP"].clone(),
        );
        self.set("world.monsters.0.objData.strMonName", json!("Rät"));
        assert_eq!(spawned(json!("rät")), Json::Null);
        self.set("world.monsters.0.objData.strMonName", json!("Rat"));
        self.set("world.monsters.3.objData.strMonName", json!("Bat"));
        self.set("world.monsters.3.objData.MonID", json!("bad"));
        assert_eq!(spawned(json!("rat")), Json::Null);
        self.set("world.monsters.3", before[3].clone());
    }

    fn check_skua_reads(&self) {
        self.set("world.monsters.0.objData.strFrame", json!("eNTER"));
        self.set(
            "world.monsters.1",
            json!({"objData":{"strFrame":" Enter ","strMonName":"Bat"}}),
        );
        self.set(
            "world.monsters.2",
            json!({"objData":{"strFrame":"Enter","strMonName":"Wolf"},"dataLeaf":{"intHP":0}}),
        );
        let monsters = self.json_text("skua.currentMonsters", json!([]));
        assert_eq!(monsters.as_array().unwrap().len(), 2);
        assert_eq!(monsters[0]["strMonName"], "Rat");
        assert_eq!(monsters[1]["intHP"], 0);

        self.set(
            "world.questTree.43",
            json!({"QuestID":43,"status":"c","sName":"Bounty"}),
        );
        self.set("world.questTree.44", json!({"QuestID":44,"status":0}));
        assert_eq!(
            self.json_text("skua.activeQuests", json!([]))
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            self.json_text("skua.completedQuests", json!([])),
            json!([{"QuestID":43,"status":"c","sName":"Bounty"}])
        );

        self.set("world.myAvatar.objData.iBagSlots", json!(1));
        self.set("world.myAvatar.iBankCount", json!(3));
        self.set("world.myAvatar.houseitems", json!([{}, {}]));
        for (kind, free) in [
            ("bag", -1.0),
            ("misc", 4.0),
            ("bank", -3.0),
            ("house", -2.0),
        ] {
            assert_eq!(self.call("skua.freeSlots", json!([kind])), free);
        }
        self.set("world.myAvatar.objData.iHouseSlots", json!(7));
        self.set("world.myAvatar.houseitems", Json::Null);
        assert_eq!(self.call("skua.freeSlots", json!(["house"])), 7.0);
        self.set(
            "ui.mcInterface",
            json!({"areaList":{"title":{"t1":{"text":"Map Town-2"}}}}),
        );
        assert_eq!(self.call("skua.mapLoaded", json!([])), true);
        assert_eq!(self.call("skua.mapTitle", json!([])), "Map Town-2");
        self.set("world.mapLoadInProgress", json!(true));
        assert_eq!(self.call("skua.mapLoaded", json!([])), false);
        assert_eq!(self.call("skua.mapTitle", json!([])), Json::Null);

        assert_eq!(
            self.json_text("skua.selfAuras", json!([])),
            self.json_text("skua.GetPlayerAura", json!(["Hero"]))
        );
        assert_eq!(
            self.call("skua.getAuraStacks", json!(["Self", "ward"])),
            3.0
        );
        self.set(
            "world.uoTree.hero.auras",
            json!([{"nam":"A,B"},{"nam":"Gone","e":1}]),
        );
        assert_eq!(
            self.call("skua.hasActiveAura", json!(["Self", ["a", "b", "Gone"]])),
            false
        );
        assert_eq!(
            self.call("skua.hasActiveAura", json!(["Self", ["other", "a,b"]])),
            true
        );
        assert_eq!(
            self.json_text("skua.targetAuras", json!([])),
            json!([{"nam":"Weak","val":4}])
        );
        assert_eq!(
            self.call("skua.hasActiveAura", json!(["Target", ["weak"]])),
            true
        );
        self.set("world.myAvatar.dataLeaf.intState", json!(2));
        assert_eq!(self.call("skua.skillTurn", json!([false]))["ready"], false);
        self.set("world.mapLoadInProgress", json!(false));
        self.set("world.myAvatar.objData.iRank", json!(4));
        assert_eq!(
            self.call("skua.skillTurn", json!([false])),
            json!({"alive":true, "ready":true, "cooldown":0.0, "rank":4.0})
        );
        let range_ready =
            |start, end, initial| self.call("skua.questRangeReady", json!([start, end, initial]));
        assert_eq!(range_ready(44, 50, 3), true);
        assert_eq!(range_ready(45, 50, 3), false);
        assert_eq!(range_ready(45, 50, 2), true);
        self.set("world.questTree.44.QuestID", json!("47"));
        assert_eq!(range_ready(45, 47, 3), true);
        self.set("world.questTree.44.QuestID", json!(1.5));
        assert_eq!(range_ready(42, 50, 2), Json::Null);
        self.set("world.questTree.44.QuestID", json!(44));
        assert_eq!(self.call("skua.questReady", json!([42, true])), false);
        assert_eq!(self.call("skua.questReady", json!([43, true])), true);
        assert_eq!(self.call("skua.questReady", json!([43, false])), false);
        self.set("cDropsUI.itemCount", json!({"1":1}));
        self.set("cDropsUI.invTree.0.dID", json!(1));
        for query in [json!(1), json!("Gem"), json!("*")] {
            assert_eq!(self.call("skua.dropReady", json!([query, true])), true);
            assert_eq!(self.call("skua.dropReady", json!([query, false])), false);
        }
        assert_eq!(self.call("skua.dropReady", json!([null, false])), true);
        assert_eq!(self.call("skua.monsterDeath", json!([])), false);
        self.set("world.myAvatar.target.dataLeaf.intHP", json!(0));
        assert_eq!(self.call("skua.monsterDeath", json!([])), true);
        self.history();
        let check_empty_target = || {
            assert_eq!(self.call("skua.targetAuras", json!([])), "[]");
            assert_eq!(
                self.call("skua.hasActiveAura", json!(["Target", ["A,B", "Weak"]])),
                false
            );
            assert_eq!(
                self.call("skua.getAuraStacks", json!(["Target", "Weak"])),
                0.0
            );
            assert_eq!(self.history(), json!([]));
        };
        check_empty_target();
        self.set("world.myAvatar.target", Json::Null);
        assert_eq!(self.call("skua.skillTurn", json!([true]))["ready"], true);
        self.set("world.myAvatar.dataLeaf.intState", json!(0));
        assert_eq!(
            self.call("skua.skillTurn", json!([true])),
            json!({"alive":false, "ready":false})
        );
        self.set("world.myAvatar.dataLeaf.intState", json!(2));
        check_empty_target();

        self.call("flash.callGameFunction0", json!(["startSelfAttack"]));
        assert_eq!(self.call("skua.monsterDeath", json!([])), true);
        assert_eq!(self.get("world.autoAttack"), false);
        assert_eq!(self.get("world.myAvatar.target"), Json::Null);
        self.history();
    }

    fn check_hasted_skill(&self) {
        self.call("flash.callGameFunction", json!(["startCooldown", 20_000]));
        let snapshot = || self.call("combat.getSnapshot", json!([false, false, false, 1 << 1]));
        let cast = || self.call("combat.useSkill", json!(["1"]));

        self.set("world.myAvatar.dataLeaf.sta.$tha", json!(0.2));
        let skills = &snapshot()["skills"];
        assert_eq!(skills[0], Json::Null);
        assert!(skills[1]["cooldown"].as_f64().unwrap() > 0.0);
        assert_eq!(cast(), false);

        self.set("world.myAvatar.dataLeaf.sta.$tha", json!(0.4));
        assert_eq!(
            snapshot()["skills"][1],
            json!({"castable":true, "cooldown":0.0})
        );
        assert_eq!(cast(), true);
    }

    fn check_skill_readiness(&self) {
        self.set("world.actions.active.5.ref", json!("i1"));
        self.set("world.actions.active.5.sArg1", json!("46"));
        self.call("flash.callGameFunction0", json!(["lockPotion"]));
        assert_eq!(self.call("skua.canUseSkill", json!([5])), "false");
        self.set("world.lockdownPotsTS", json!(0));
        assert_eq!(self.call("skua.canUseSkill", json!([5])), "true");
        self.call("flash.callGameFunction0", json!(["startCooldown"]));
        self.check_fresh_cooldown();
        assert_eq!(self.call("skua.canUseSkill", json!([1])), "false");
        assert_eq!(
            self.call("combat.getSkillCooldownRemaining", json!([2])),
            0.0
        );
        self.call("flash.callGameFunction", json!(["clearGlobalTimestamp"]));
        assert_eq!(self.call("skua.globalCooldownRemaining", json!([])), "0");
    }

    fn check_auras(&self) {
        let auras = self.json_text("skua.GetPlayerAura", json!(["Hero"]));
        assert_eq!(auras[0]["cLeaf"], "cycle_");
        assert_eq!(auras[0]["val"], 2.5);
        assert_eq!(auras[1]["val"], 1);
        assert_eq!(
            self.call("skua.GetAurasValue", json!(["Self", "missing"])),
            444.0
        );
        assert_eq!(
            self.call("skua.GetAuraRuleStacks", json!(["Self", "ward"])),
            "3"
        );
        assert_eq!(
            self.call("skua.GetAuraRuleStacks", json!(["Self", null])),
            "0"
        );
        assert_eq!(
            self.call("skua.HasAnyActiveAura", json!(["Self", "other, Ward"])),
            "true"
        );
        let hud = self.json_text("skua.GetAuraSnapshots", json!(["Self"]));
        assert_eq!(hud[0]["nam"], "Burn");
        assert_eq!(hud[1]["desc"], "Shield");
        let weak = json!([{"nam":"Weak","val":4}]);
        assert_eq!(self.json_text("skua.GetMonsterAuraByID", json!([9])), weak);
        self.set(
            "world.uoTree.hero.auras",
            json!([
                {"nam":"Gone","e":1,"val":9}, {"nam":"Live","e":0,"val":"invalid"},
                {"nam":"Other","e":2,"val":"3"}
            ]),
        );
        let active = json!([{"nam":"Live","e":0,"val":1},{"nam":"Other","e":2,"val":"3"}]);
        assert_eq!(
            self.json_text("skua.GetPlayerAura", json!(["Hero"])),
            active
        );
        let gone = json!(["Self", "Gone"]);
        assert_eq!(self.call("skua.GetAurasValue", gone.clone()), 444.0);
        assert_eq!(self.call("skua.HasAnyActiveAura", gone.clone()), "false");
        assert_eq!(self.call("skua.GetAuraRuleStacks", gone), "0");
        assert_eq!(
            self.call("skua.GetAurasValue", json!(["Self", "Live"])),
            1.0
        );
        assert_eq!(
            self.call("skua.GetAuraRuleStacks", json!(["Self", "Live"])),
            "1"
        );
        self.set(
            "world.uoTree.hero.hudAuras",
            json!({"Ward":{"n":2}, "WARD":{"n":7}, "ward":null, "Empty":null}),
        );
        assert_eq!(
            self.call("skua.GetAuraRuleStacks", json!(["Self", "empty"])),
            "0"
        );
        assert_eq!(
            self.call("skua.GetAuraRuleStacks", json!(["Self", "ward"])),
            "7"
        );
        self.set("world.uoTree.hero.auras", json!([{"nam":"A,B"}]));
        assert_eq!(
            self.call("skua.HasAnyActiveAura", json!(["Self", "A,B"])),
            "false"
        );
    }

    fn check_fresh_cooldown(&self) {
        let remaining = self.call("combat.getSkillCooldownRemaining", json!([1]));
        let ms = remaining.as_f64().unwrap();
        assert!((29_000.0..=30_000.0).contains(&ms), "{ms}");
    }

    fn check_bank_search(&self, advance: &mut dyn FnMut(u32)) {
        let open = || self.call("flash.callGameFunction0", json!(["openBank"]));
        let presenting = |visible: bool| self.call("settings.setPresenting", json!([visible]));
        let listeners = |expected: u32| {
            assert_eq!(self.get("favoriteListeners"), expected);
            for event in ["refreshItems", "refreshBank", "refreshInventory"] {
                assert_eq!(
                    self.get(&format!("bank.layout.events.{event}.length")),
                    expected
                );
            }
        };
        self.set(
            "world.bankinfo",
            json!({"BankArray": [{
                "sName":"Sword", "_aqk":"1", "_aqn":"sword", "sMeta":"gold:1.2"
            }]}),
        );
        let name = "world.bankinfo.BankArray.0._aqn";
        open();
        self.call("extras.setBankSearchEnabled", json!([true]));
        listeners(1);
        assert_eq!(self.get(name), "sword\u{1}gold +20%");
        assert_eq!(self.get("bank.refreshes"), 1);
        presenting(false);
        listeners(0);
        assert_eq!(self.get(name), "sword\u{1}gold +20%");
        presenting(true);
        listeners(1);
        assert_eq!(self.get("bank.refreshes"), 1);
        open();
        advance(2);
        assert_eq!(
            self.get("previousBank.layout.events.refreshInventory.length"),
            0
        );
        listeners(1);
        self.call("extras.setBankSearchEnabled", json!([false]));
        listeners(0);
        assert_eq!(self.get(name), "sword");
        assert_eq!(self.get("bank.refreshes"), 1);
    }

    fn check_visuals(&self, advance: &mut dyn FnMut(u32)) {
        self.call("flash.callGameFunction0", json!(["setupNames"]));
        self.call("settings.setCustomName", json!(["Hero"]));
        self.call("settings.setCustomGuild", json!(["Test"]));
        let Session(shared) = self.0;
        let player = shared.player().unwrap();
        for _ in 0..10 {
            advance(1);
            player.lock().unwrap().render();
        }
        for (field, text) in [
            ("world.myAvatar.pMC.pname.ti", "Hero"),
            ("world.myAvatar.pMC.pname.tg", "< Test >"),
            ("ui.mcPortrait.strName", "HERO"),
            ("ui.mcPortraitTarget.strName", "HERO"),
        ] {
            assert_eq!(self.get(&format!("{field}.text")), text);
            assert_eq!(self.get(&format!("{field}.writes")), 1);
        }
        self.set("world.myAvatar.pMC.pname.ti.text", json!("Original"));
        self.set("ui.mcPortrait.strName.text", json!("ORIGINAL"));
        for _ in 0..2 {
            self.call("flash.callGameFunction0", json!(["combatPacket"]));
            player.lock().unwrap().render();
            assert_eq!(self.get("world.myAvatar.pMC.pname.ti.text"), "Hero");
            assert_eq!(self.get("ui.mcPortrait.strName.text"), "HERO");
            assert_eq!(self.get("world.myAvatar.pMC.pname.ti.writes"), 3);
            assert_eq!(self.get("ui.mcPortrait.strName.writes"), 3);
            assert_eq!(self.get("world.myAvatar.pMC.pname.tg.writes"), 1);
        }
        advance(1);
        self.set("ui.mcPortrait.strName.text", json!("ORIGINAL"));
        player.lock().unwrap().render();
        assert_eq!(self.get("ui.mcPortrait.strName.text"), "HERO");
        assert_eq!(self.get("ui.mcPortrait.strName.writes"), 5);
        assert_eq!(self.get("world.myAvatar.pMC.pname.ti.writes"), 3);
        self.call("extras.setBankSearchEnabled", json!([true]));
        self.call("settings.setOtherPlayersVisible", json!([false]));
        self.call("settings.setAdsVisible", json!([false]));
        self.call("settings.setPresenting", json!([false]));
        self.set("world.myAvatar.pMC.pname.ti.text", json!("Original"));
        self.set("ui.mcPortrait.strName.text", json!("ORIGINAL"));
        self.set("world.avatars.4.pMC.mcChar", json!({"visible":true}));
        self.set("mcGameMenu", json!({"mcImages":{"visible":true}}));
        self.call("flash.callGameFunction0", json!(["combatPacket"]));
        let reads = self.get("bankReads").as_u64().unwrap();
        assert!(reads > 0);
        advance(10);
        player
            .lock()
            .unwrap()
            .mutate_with_update_context(|context| {
                assert!(!context.stage.invalidated());
                context.stage.set_invalidated(true);
            });
        player.lock().unwrap().render();
        assert_eq!(self.get("ui.mcPortrait.strName.text"), "ORIGINAL");
        assert_eq!(self.get("bankReads"), reads);
        assert_eq!(self.get("world.myAvatar.pMC.pname.ti.text"), "Original");
        assert_eq!(self.get("world.avatars.4.pMC.mcChar.visible"), true);
        assert_eq!(self.get("mcGameMenu.mcImages.visible"), true);
        assert_eq!(
            self.json_text(
                "flash.callGameFunction",
                json!(["stage.hasEventListener", "enterFrame"])
            ),
            false
        );

        self.call("settings.setPresenting", json!([true]));
        assert_eq!(self.get("bankReads"), reads + 1);
        assert_eq!(self.get("world.myAvatar.pMC.pname.ti.text"), "Hero");
        assert_eq!(self.get("world.avatars.4.pMC.mcChar.visible"), false);
        assert_eq!(self.get("mcGameMenu.mcImages.visible"), false);
        self.set("mcGameMenu.mcImages.visible", json!(true));
        self.call("settings.setPresenting", json!([false]));
        self.call("settings.setPresenting", json!([true]));
        assert_eq!(self.get("mcGameMenu.mcImages.visible"), true);
    }

    fn check_frame_effects(&self, advance: &mut dyn FnMut(u32)) {
        self.set("mcGameMenu", json!({"mcImages":{"visible":true}}));
        for _ in 0..2 {
            self.call("settings.setAdsVisible", json!([false]));
            advance(2);
            assert_eq!(self.get("mcGameMenu.mcImages.visible"), false);
            assert_eq!(self.get("world.objInfo.firstNews"), true);
            self.call("settings.setAdsVisible", json!([true]));
            self.set("mcGameMenu.mcImages.visible", json!(true));
            self.set("world.objInfo.firstNews", json!(false));
        }

        let collisions = "settings.setCollisionsEnabled";
        let players = "settings.setOtherPlayersVisible";
        self.set("world", Json::Null);
        for enabled in [false, true, false] {
            self.call(collisions, json!([enabled]));
            self.call(players, json!([enabled]));
            advance(2);
        }
        self.call("settings.setPresenting", json!([false]));
        self.set(
            "world",
            json!({
                "arrSolid":[4], "arrSolidR":[5],
                "avatars":[{"pMC":{"mcChar":{"visible":true}}}]
            }),
        );
        advance(2);
        assert_eq!(self.get("world.arrSolid"), json!([]));
        assert_eq!(self.get("world.arrSolidR"), json!([]));
        assert_eq!(self.get("world.avatars.0.pMC.mcChar.visible"), true);
        self.call("settings.setPresenting", json!([true]));
        assert_eq!(self.get("world.avatars.0.pMC.mcChar.visible"), false);
        self.call(collisions, json!([true]));
        self.call(players, json!([true]));
        assert_eq!(self.get("world.arrSolid"), json!([4]));
        assert_eq!(self.get("world.arrSolidR"), json!([5]));
        assert_eq!(self.get("world.avatars.0.pMC.mcChar.visible"), true);
    }

    fn check_redact(&self, advance: &mut dyn FnMut(u32)) {
        self.call("flash.callGameFunction0", json!(["setupRedact"]));
        self.call("extras.setChatRecallEnabled", json!([true]));
        let Session(shared) = self.0;
        let player = shared.player().unwrap();
        let mut frame = || {
            advance(1);
            player.lock().unwrap().render();
        };
        let game = |name: &str, args: Json| {
            let mut call = vec![json!(name)];
            call.extend(args.as_array().unwrap().iter().cloned());
            self.json_text("flash.callGameFunction", Json::Array(call))
        };
        let listening = || {
            [
                "stage.render",
                "stage.enterFrame",
                "sfc.onExtensionResponse",
            ]
            .map(|listener| {
                let (object, event) = listener.split_once('.').unwrap();
                game(&format!("{object}.hasEventListener"), json!([event])) == true
            })
        };
        let wearing = |uid: u32, slot: &str| game("wearing", json!([uid, slot]));
        let eqp = |uid: u32| self.get(&format!("world.avatars.{uid}.objData.eqp"));
        let equipped = [eqp(3), eqp(4)];
        assert_eq!(listening(), [false; 3]);

        self.call("settings.setRedacted", json!([true]));
        assert_eq!(listening(), [true; 3]);
        let redacted = [
            ("world.avatars.3.pMC.pname.ti.text", json!("Player")),
            ("world.avatars.3.pMC.pname.tg.text", json!("")),
            ("world.avatars.4.pMC.pname.ti.text", json!("Player")),
            ("world.avatars.4.pMC.bubble.visible", json!(false)),
            ("ui.mcPortrait.strName.text", json!("PLAYER")),
            ("ui.mcPortrait.mcHead.head.helm.visible", json!(false)),
            ("ui.mcPortrait.mcHead.head.hair.visible", json!(true)),
            ("ui.mcPortrait.mcHead.backhair.visible", json!(false)),
            ("ui.mcPortraitTarget.strName.text", json!("PLAYER")),
            ("ui.mcPortraitTarget.mcHead.head.helm.visible", json!(false)),
            ("ui.mcPortraitTarget.mcHead.backhair.visible", json!(false)),
            ("ui.mcInterface.mcGold.visible", json!(false)),
            ("ui.mcInterface.t1.visible", json!(false)),
            ("ui.mcInterface.tt.text", json!("To Player: ")),
            ("ui.mcInterface.ncPrefix.text", json!("To Player:")),
            ("ui.mcInterface.te.displayAsPassword", json!(true)),
            ("ui.mcInterface.ncText.displayAsPassword", json!(true)),
            ("ui.mcPopup.mergeGoldPill.visible", json!(false)),
            ("ui.mcPopup.mergeAcPill.visible", json!(false)),
            ("ui.mcPopup.costPill.visible", json!(true)),
            ("ui.mcPopup.statRow.visible", json!(true)),
            ("ui.nc.visible", json!(false)),
            ("ui.mcInterface.areaList.cnt.visible", json!(false)),
            ("ui.mcInterface.areaList.title.t1.text", json!("Battleon")),
            ("world.map.txtHouse.text", json!("Player's House")),
        ];
        for (path, value) in &redacted {
            assert_eq!(&self.get(path), value, "{path}");
        }
        assert_eq!(
            game("portraitFace", json!(["mcPortrait"])),
            json!("mcHeadM")
        );
        assert_eq!(
            game("portraitFace", json!(["mcPortraitTarget"])),
            json!("mcHeadF")
        );
        assert_eq!(
            game("partyLabels", json!([])),
            json!([["Guest", false, true], ["Player", true, false]])
        );
        for uid in [3, 4] {
            assert_eq!(
                self.get(&format!("world.avatars.{uid}.pMC.mcChar.visible")),
                false
            );
        }

        for _ in 0..20 {
            if wearing(4, "weapon") == "sword01" {
                break;
            }
            frame();
        }
        let dressed = [
            ("mcChar.visible", json!(true)),
            ("mcChar.cape.visible", json!(false)),
            ("mcChar.weaponOff.visible", json!(false)),
            ("mcChar.gauntlet.visible", json!(false)),
            ("mcChar.head.helm.visible", json!(false)),
            ("mcChar.head.hair.visible", json!(true)),
            ("mcChar.backhair.visible", json!(true)),
            ("cShadow.visible", json!(false)),
            ("shadow.alpha", json!(1)),
            ("isRasterized", json!(false)),
        ];
        for uid in [3, 4] {
            for (path, value) in &dressed {
                let path = format!("world.avatars.{uid}.pMC.{path}");
                assert_eq!(&self.get(&path), value, "{path}");
            }
            assert_eq!(
                self.get(&format!("world.avatars.{uid}.petMC.visible")),
                false
            );
            assert_eq!(wearing(uid, "weapon"), "sword01");
        }
        assert_eq!(wearing(3, "chest"), "PeasantMChest");
        assert_eq!(wearing(4, "chest"), "PeasantFChest");
        assert_eq!(
            self.get("world.avatars.4.pMC.mcChar.frames"),
            json!(["Idle"])
        );
        let history = self.history();
        for entry in [
            json!(["derasterize", "Guest"]),
            json!(["dress", "Hero", "Peasant"]),
            json!(["dress", "Guest", "Peasant"]),
        ] {
            assert_eq!(
                history
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| **e == entry)
                    .count(),
                1,
                "{entry} in {history}"
            );
        }

        game("equip", json!([3]));
        game("rasterizeAvatar", json!([4]));
        self.call("flash.callGameFunction0", json!(["combatPacket"]));
        player.lock().unwrap().render();
        assert_eq!(wearing(3, "chest"), "PeasantMChest");
        assert_eq!(self.get("world.avatars.4.pMC.isRasterized"), true);
        assert_eq!(self.history(), json!([["dress", "Hero", "Peasant"]]));
        frame();
        assert_eq!(self.history(), json!([]));

        game("lateArmorLoad", json!([4]));
        frame();
        assert_eq!(self.get("world.avatars.4.pMC.isRasterized"), false);
        assert_eq!(wearing(4, "chest"), "PeasantFChest");
        assert_eq!(
            game("slotAudit", json!([4])),
            json!([1, "PeasantFHip", false, 2, true])
        );
        assert_eq!(
            self.history(),
            json!([["derasterize", "Guest"], ["dress", "Guest", "Peasant"]])
        );

        self.set("ui.mcInterface.te.text", json!("hello there"));
        game("chatKey", json!([13]));
        self.set("ui.mcInterface.te.text", json!(""));
        game("chatKey", json!([38]));
        assert_eq!(self.get("ui.mcInterface.te.text"), "");

        self.call("settings.setPresenting", json!([false]));
        assert_eq!(listening(), [false; 3]);
        self.set("world.avatars.3.pMC.pname.ti.text", json!("Hero"));
        for _ in 0..3 {
            frame();
        }
        assert_eq!(self.get("world.avatars.3.pMC.pname.ti.text"), "Hero");
        assert_eq!(self.get("ui.nc.visible"), false);
        self.call("settings.setPresenting", json!([true]));
        assert_eq!(self.get("world.avatars.3.pMC.pname.ti.text"), "Player");

        self.call("settings.setCustomName", json!(["Alias"]));
        frame();
        assert_eq!(self.get("world.avatars.3.pMC.pname.ti.text"), "Player");
        assert_eq!(self.get("ui.mcPortrait.strName.text"), "PLAYER");
        self.set("ui.mcInterface.tt.text", json!("To Second: "));
        frame();
        assert_eq!(self.get("ui.mcInterface.tt.text"), "To Player: ");

        self.history();
        self.call("settings.setRedacted", json!([false]));
        let mut history: Vec<Json> = self.history().as_array().unwrap().clone();
        history.sort_by_key(Json::to_string);
        assert_eq!(
            history,
            [
                json!(["equip", "Guest", "Weapon", "items/axes/axe.swf", "Axe"]),
                json!(["equip", "Guest", "co", "items/armors/robe.swf", "Robe"]),
                json!(["equip", "Hero", "Weapon", "items/swords/blade.swf", "Blade"]),
                json!(["equip", "Hero", "ar", "classes/M/hero.swf", "Hero"]),
                json!(["name", "Guest"]),
                json!(["name", "Hero"]),
                json!(["portrait", "Hero"]),
                json!(["target", "Guest"]),
            ]
        );
        assert_eq!(self.get("world.avatars.3.pMC.pname.ti.text"), "Alias");
        assert_eq!(self.get("world.avatars.4.pMC.pname.ti.text"), "Guest");
        assert_eq!(self.get("ui.mcPortrait.strName.text"), "ALIAS");
        for (path, value) in [
            ("ui.mcPortrait.mcHead.head.helm.visible", json!(true)),
            ("ui.mcPortrait.mcHead.head.hair.visible", json!(false)),
            ("ui.mcInterface.mcGold.visible", json!(true)),
            ("ui.mcInterface.t1.visible", json!(true)),
            ("ui.mcInterface.tt.text", json!("To Second: ")),
            ("ui.mcInterface.ncPrefix.text", json!("To Friend:")),
            ("ui.mcInterface.te.displayAsPassword", json!(false)),
            ("ui.mcInterface.ncText.displayAsPassword", json!(false)),
            ("ui.mcPopup.mergeGoldPill.visible", json!(true)),
            ("ui.mcPopup.mergeAcPill.visible", json!(true)),
            ("ui.mcPopup.costPill.visible", json!(true)),
            ("ui.mcPopup.statRow.visible", json!(true)),
            ("ui.nc.visible", json!(true)),
            ("ui.mcInterface.areaList.cnt.visible", json!(true)),
            (
                "ui.mcInterface.areaList.title.t1.text",
                json!("battleon-12345"),
            ),
            ("world.map.txtHouse.text", json!("Hero's House")),
        ] {
            assert_eq!(self.get(path), value, "{path}");
        }
        assert_eq!(
            game("portraitFace", json!(["mcPortrait"])),
            json!("CustomFace")
        );
        assert_eq!(
            game("portraitFace", json!(["mcPortraitTarget"])),
            json!("CustomFace")
        );
        assert_eq!(
            game("partyLabels", json!([])),
            json!([["Guest", true, true]])
        );
        for uid in [3, 4] {
            for (path, value) in [
                ("mcChar.cape.visible", json!(true)),
                ("mcChar.weaponOff.visible", json!(true)),
                ("mcChar.gauntlet.visible", json!(true)),
                ("mcChar.head.helm.visible", json!(true)),
                ("mcChar.head.hair.visible", json!(false)),
                ("mcChar.backhair.visible", json!(false)),
                ("cShadow.visible", json!(true)),
                ("shadow.alpha", json!(0)),
            ] {
                let path = format!("world.avatars.{uid}.pMC.{path}");
                assert_eq!(self.get(&path), value, "{path}");
            }
            assert_eq!(
                self.get(&format!("world.avatars.{uid}.petMC.visible")),
                true
            );
        }
        assert_eq!([eqp(3), eqp(4)], equipped);
        assert_eq!(listening(), [true, true, true]);
        self.call("settings.setCustomName", json!([""]));
        game("chatKey", json!([38]));
        assert_eq!(self.get("ui.mcInterface.te.text"), "hello there");

        self.call("flash.callGameFunction0", json!(["setupCloneMonster"]));
        self.call("settings.setOtherPlayersVisible", json!([false]));
        self.call("settings.setRedacted", json!([true]));
        frame();
        assert_eq!(self.get("world.monsters.0.pMC.pname.ti.text"), "Player");
        assert_eq!(
            self.call("world.getMonster", json!([{"name": "Hero"}]))["objData"]["MonMapID"],
            9.0
        );
        assert_eq!(self.get("world.monsters.0.pMC.mcChar.visible"), true);
        assert_eq!(
            self.get("world.monsters.0.pMC.mcChar.backhair.visible"),
            false
        );
        assert_eq!(game("cloneWearing", json!(["chest"])), "PeasantMChest");
        assert_eq!(game("cloneWearing", json!(["weapon"])), "sword01");
        assert_eq!(game("cloneHeadInfo", json!([])), json!(["mcHeadM", 3]));
        assert_eq!(self.get("ui.mcInterface.mcGold.visible"), false);

        self.call("settings.setPresenting", json!([false]));
        self.history();
        self.call("settings.setRedacted", json!([false]));
        let mut hidden_restore: Vec<Json> = self.history().as_array().unwrap().clone();
        hidden_restore.sort_by_key(Json::to_string);
        assert!(
            hidden_restore.contains(&json!([
                "equip",
                "Hero",
                "ar",
                "classes/M/hero.swf",
                "Hero"
            ])),
            "{hidden_restore:?}"
        );
        assert!(
            hidden_restore.contains(&json!([
                "equip",
                "Guest",
                "co",
                "items/armors/robe.swf",
                "Robe"
            ])),
            "{hidden_restore:?}"
        );
        assert!(
            hidden_restore.contains(&json!(["copyClone"])),
            "{hidden_restore:?}"
        );
        self.call("settings.setPresenting", json!([true]));
        assert_eq!(self.get("world.monsters.0.pMC.pname.ti.text"), "Hero");
        assert_eq!(self.get("world.monsters.0.pMC.pAV.objData.MonMapID"), 9);
        assert_eq!(game("cloneHeadInfo", json!([])), json!(["CustomFace", 3]));
        assert_eq!(self.get("world.avatars.3.petMC.visible"), true);
        assert_eq!(self.get("world.avatars.4.petMC.visible"), false);
        self.call("settings.setOtherPlayersVisible", json!([true]));
    }

    fn check_redacted_login(&self) {
        self.call("flash.callGameFunction0", json!(["setupLogin"]));
        let masks = || self.json_text("flash.callGameFunction0", json!(["loginMasks"]));
        assert_eq!(masks(), json!([false, false]));
        self.call("settings.setRedacted", json!([true]));
        assert_eq!(masks(), json!([true, false]));
        assert_eq!(self.get("mcLogin.sl.txtServerSelect.visible"), false);
        self.call("settings.setRedacted", json!([false]));
        assert_eq!(masks(), json!([false, false]));
        assert_eq!(self.get("mcLogin.sl.txtServerSelect.visible"), true);
    }

    fn check_disconnect(&self) {
        self.call("flash.callGameFunction0", json!(["startCooldown"]));
        self.set("world.myAvatar.dataLeaf.sta", Json::Null);
        self.check_fresh_cooldown();
        for field in ["world.myAvatar.dataLeaf", "world.myAvatar"] {
            self.set(field, Json::Null);
            assert_eq!(
                self.call("combat.getSkillCooldownRemaining", json!([1])),
                0.0
            );
        }

        let missing = "Error: Couldn't get Monster Object Tree";
        assert_eq!(self.call("skua.GetMonsterAuraByName", json!([null])), "[]");
        assert_eq!(self.call("skua.GetMonsterAuraByID", json!([99])), missing);
        assert_eq!(
            self.call("skua.GetMonsterAuraByName", json!(["Cat"])),
            missing
        );
        self.set("world.uoTree", Json::Null);
        self.set("world.monTree", Json::Null);
        for disconnected in [false, true] {
            if disconnected {
                self.set("world", Json::Null);
            }
            assert_eq!(self.call("skua.GetPlayerAura", json!(["Hero"])), "[]");
            assert_eq!(self.call("skua.GetMonsterAuraByID", json!([9])), "[]");
            assert_eq!(self.call("skua.GetMonsterAuraByName", json!(["Rat"])), "[]");
        }
    }

    fn check_logged_out_target(&self) {
        for field in ["world.myAvatar", "world"] {
            self.set(field, Json::Null);
            assert_eq!(self.call("skua.hasTarget", json!([])), false);
            assert_eq!(self.call("skua.getTargetMonster", json!([])), "{}");
        }
    }

    fn check_cutscenes(&self, advance: &mut dyn FnMut(u32)) {
        let skip = |enabled| self.call("settings.setSkipCutscenes", json!([enabled]));
        let start =
            |cell: &str| self.call("flash.callGameFunction", json!(["startCutscene", cell]));
        let finish = || self.call("flash.callGameFunction0", json!(["finishMovie"]));
        let movies = || self.get("mcExtSWF.numChildren");
        let arrived = |cell: &str, visible: bool| {
            assert_eq!(
                self.history(),
                json!([["jump", cell, "Left", false], "clear"])
            );
            assert_eq!(movies(), 0);
            assert_eq!(self.get("ui.visible"), true);
            assert_eq!(self.get("world.visible"), visible);
        };

        self.set("stage.frameRate", json!(2));
        self.call("settings.setWorldVisible", json!([false]));
        skip(true);
        advance(1_000 / TICK_MS);
        assert_eq!(self.history(), json!(["clear"]));
        assert_eq!(self.get("world.visible"), false);

        start("Cut1");
        finish();
        advance(1_000 / TICK_MS);
        arrived("Cut1", false);

        start("Cut3");
        self.set("stage.frameRate", json!(1));
        advance(2_000 / TICK_MS);
        arrived("Cut3", false);
        assert_eq!(self.get("ldrMC.history"), json!({}));
        assert_eq!(self.get("ldrMC.parent"), Json::Null);

        self.set("stage.frameRate", json!(24));
        self.call("settings.setWorldVisible", json!([true]));
        self.call("flash.callGameFunction0", json!(["startForegroundLoad"]));
        advance(4);
        start("Cut4");
        advance(4);
        arrived("Cut4", true);
        assert_eq!(
            self.get("ldrMC.history"),
            json!({"front": {"dest": "foreground"}})
        );
        assert_eq!(self.get("numChildren"), 1);

        start("Cut5");
        skip(false);
        finish();
        advance(4);
        assert_eq!(self.history(), json!([["jump", "Cut5", "Left", false]]));
        assert_eq!(movies(), 1);
        skip(true);
        advance(4);
        assert_eq!(movies(), 0);
        assert_eq!(self.history(), json!(["clear"]));

        for (world, ui, loading) in [
            (false, true, false),
            (true, false, false),
            (false, false, true),
        ] {
            self.set("world.visible", json!(world));
            self.set("ui.visible", json!(ui));
            self.set("world.mapLoadInProgress", json!(loading));
            skip(true);
            advance(2);
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.get("world.visible"), world);
            assert_eq!(self.get("ui.visible"), ui);
        }

        self.set("world.mapLoadInProgress", json!(false));
        skip(true);
        advance(2);
        assert_eq!(self.history(), json!(["clear"]));
        assert_eq!(self.get("world.visible"), true);
        assert_eq!(self.get("ui.visible"), true);
    }
}

#[test]
fn warm_skua_voucher_checks_never_call_flash_and_late_bank_replies_are_ignored() {
    use crate::bridge::{
        Event, Value, paths,
        testing::{FakeLoader, packet},
    };
    use std::rc::Rc;

    let flash = Rc::new(FakeLoader::new(|_, _| Ok(Value::String("[]".into()))));
    let session = Session::with_loader(flash.clone());
    let game = Callbacks(&session);
    let login = || {
        session.publish_for_test(packet(json!(["loginResponse", "-1", "1", "7", "Hero"])));
        session.publish_for_test(packet(
            json!({"cmd":"initUserData","uid":7,"data":{"CharID":42}}),
        ));
        session.publish_for_test(packet(
            json!({"cmd":"loadInventoryBig","items":[],"hitems":[],"titems":[]}),
        ));
    };
    login();
    let bank = session.bank_request(42).unwrap();
    bank.receive(b"[]");
    let name = "Voucher of Nulgath (non-mem)";
    let find = |path: &str| game.json_text("skua.findItemsByName", json!([path, name]));
    for _ in 0..10 {
        assert_eq!(game.get(paths::TEMP), json!([]));
        assert_eq!(find(paths::BAG), json!([]));
        assert_eq!(game.get(paths::HOUSE), json!([]));
        assert_eq!(find(paths::BANK), json!([]));
    }
    session.publish_for_test(packet(
        json!({"cmd":"addItems","items":{"17":{"sName":name,"iQty":1}}}),
    ));
    assert_eq!(find(paths::BAG)[0]["sName"], name);
    assert_eq!(flash.total_calls(), 0);

    session.publish_for_test(Event::Connection {
        status: "OnConnectionLost".into(),
    });
    login();
    bank.receive(br#"[{"ItemID":17,"sName":"Voucher of Nulgath (non-mem)","iQty":1}]"#);
    assert_eq!(find(paths::BANK), json!([]));
    assert_eq!(flash.calls(), ["skua.findItemsByName"]);
}
