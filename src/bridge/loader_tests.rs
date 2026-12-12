use super::{Bridge, CallError, EXPORTS, Loader, Value, from_json, to_json};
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
    fs::write(game.join("api/data/gameversion"), r#"{"sFile":"Game.swf"}"#).unwrap();
    let ui = root.join("ui");
    for class in [
        "QFrameMC",
        "LPFElementInvAQRow",
        "LPFElementListItemItem",
        "liteAssets.draw.dEntry",
        "MonsterMC",
        "LPFPanelBg",
        "LPFPanelBg2",
        "LPFPanelShopAQ",
        "LPFPanelMergeShop",
        "LPFPanelListShopInvA",
    ] {
        let (package, name) = class.rsplit_once('.').unwrap_or(("", class));
        let file = ui.join(class.replace('.', "/") + ".as");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            file,
            format!("package {package} {{ public class {name} {{}} }}"),
        )
        .unwrap();
    }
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
    root
}

#[test]
#[ignore = "requires AS3_SDK to compile the offline game"]
fn loader_callbacks() {
    let loader = include_bytes!("../../assets/loader.swf").as_slice();
    let baseline =
        std::env::var_os("MIRA_TEST_BASELINE_LOADER").map(|path| fs::read(path).unwrap());
    let root = game_fixture(true);
    with_game(&root, loader, |game, advance| {
        verify_callbacks(game, advance);
        game.check_failed_cutscene("settings.skipCutscenes");
        game.check_classic_drop_names();
        game.check_requested_pad(advance);
        game.check_arrival_guards(advance);
    });
    with_game(&root, loader, |game, _| {
        game.check_sparse_monsters();
        game.check_sparse_drops();
    });
    if let Some(bytes) = &baseline {
        with_game(&root, bytes, verify_callbacks);
    }

    let root = game_fixture(false);
    for bytes in std::iter::once(loader).chain(baseline.as_deref()) {
        with_game(&root, bytes, |game, _| {
            game.check_uncategorized_inventory();
            game.check_disconnect();
        });
    }
    fs::remove_dir_all(root).unwrap();
}

const TICK_MS: u32 = 50;

fn with_game(root: &Path, loader: &[u8], check: impl FnOnce(&Callbacks, &mut dyn FnMut(u32))) {
    let mut executor = NullExecutor::new();
    let bridge = Bridge::default();
    let movie = SwfMovie::from_data(loader, "file:///mira/loader.swf".into(), None, None).unwrap();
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
    game.check_effects();
    game.call("settings.setCollisionsEnabled", json!([false]));
    game.set("world.arrSolid", json!([3]));
    advance(2);
    assert_eq!(game.get("world.arrSolid"), json!([]));
    game.call("settings.setCollisionsEnabled", json!([true]));
    assert_eq!(game.get("world.arrSolid"), json!([3]));

    game.check_pad_choices(advance);

    game.call("flash.callGameFunction", json!(["account", null]));
    game.call("flash.callGameFunction0", json!(["addLoginModal"]));
    assert_eq!(game.call("skua.connectToServer", json!([SERVER])), "true");
    assert_eq!(game.history(), json!([]));
    advance(24);
    assert_eq!(game.history(), json!([]));
    game.call("flash.callGameFunction", json!(["account", {"iAge":20}]));
    advance(22);
    assert_eq!(
        game.history(),
        json!([["track", "4"], "closed", ["connect", "test", 5588]])
    );
    assert_eq!(game.get("chatF.iChat"), 2);
    assert_eq!(game.get("mcLogin.ModalStack.numChildren"), 0);
    game.check_login_window(advance);
}

const SERVER: &str =
    r#"{"sName":"Twilly","sIP":"test","iPort":5588,"bOnline":1,"iCount":4,"iMax":2000,"iChat":2}"#;

struct Callbacks<'a>(&'a Bridge);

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

    fn check_login_window(&self, advance: &mut dyn FnMut(u32)) {
        let connected = json!([["track", "4"], ["connect", "test", 5588]]);
        for (delay_ms, expected) in [
            (17_000, &connected),
            (24_500, &connected),
            (25_500, &json!([])),
        ] {
            self.call("flash.callGameFunction", json!(["account", null]));
            self.call("skua.connectToServer", json!([SERVER]));
            advance(delay_ms / TICK_MS);
            assert_eq!(self.history(), json!([]));
            self.call("flash.callGameFunction", json!(["account", {"iAge":20}]));
            advance(24);
            assert_eq!(&self.history(), expected, "login after {delay_ms} ms");
        }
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
        assert_eq!(self.call("skua.gender", json!([])), r#""F""#);
        assert_eq!(
            self.json_text("skua.getAvatar", json!([4]))["strUsername"],
            "Guest"
        );
        assert!(matches!(
            self.0.call("skua.getAvatar", vec![Value::Number(99.0)]),
            Err(CallError::Threw { .. })
        ));
        assert_eq!(
            self.json_text("skua.getLoadouts", json!([]))["Test"]["ar"],
            123
        );
        assert_eq!(self.call("skua.clickServer", json!(["twilly"])), "true");
        assert_eq!(self.call("skua.clickServer", json!(["wIL"])), "true");
        self.call("skua.walkTo", json!([5, 6, 0]));
        self.call("skua.walkTo", json!([7, 8, 8]));
        self.call("skua.jumpCorrectRoom", json!(["r2", "Left"]));
        self.call("skua.jumpCorrectRoom", json!(["r3", "Right", false, true]));
        assert_eq!(
            self.history(),
            json!([
                "click",
                "click",
                ["walk", 5, 6, 0],
                ["move", 5, 6, 0],
                ["walk", 7, 8, 13],
                ["move", 7, 8, 13],
                ["jump", "r2", "Left", false],
                ["jump", "r3", "Right", true]
            ])
        );
    }

    fn position(&self) -> Json {
        self.call("player.getPosition", json!([]))
    }

    fn start_jump(&self, client_only: bool) {
        self.call("flash.callGameFunction0", json!(["enterMap"]));
        self.call(
            "skua.jumpCorrectRoom",
            json!(["r2", "Right", true, client_only]),
        );
        assert_eq!(
            self.history(),
            json!([["jump", "r2", "Right", client_only]])
        );
    }

    fn check_pad_choices(&self, advance: &mut dyn FnMut(u32)) {
        for (bound, pad, client_only) in [
            ("Left", "Left", false),
            ("Right", "Right", true),
            ("Right", "Right", false),
            ("Left,Right", "Right", true),
            ("Left,Right", "Right", false),
        ] {
            self.start_jump(client_only);
            self.set("world.map.label", json!("r2"));
            self.set("world.bitWalk", json!(true));
            advance(200 / TICK_MS);
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.position(), json!([480.0, 275.0]));
            self.call("flash.callGameFunction", json!(["land", bound]));
            advance(44);
            assert_eq!(self.history(), json!([["jump", "r2", pad, client_only]]));
            let x = if pad == "Right" { 813.0 } else { 147.0 };
            assert_eq!(self.position(), json!([x, 310.0]));
        }

        for (names, bound, plain, expected) in [
            ("Left", true, true, None),
            ("Left", false, false, None),
            ("Left", true, false, Some("Left")),
            ("West", true, false, Some("West")),
            ("West,Left", true, false, Some("Left")),
            ("Up,Spawn", true, false, Some("Up")),
        ] {
            self.start_jump(true);
            self.call(
                "flash.callGameFunction",
                json!(["land", names, bound, plain]),
            );
            self.set("world.bitWalk", json!(true));
            advance(44);
            let position = if expected.is_some() {
                [147.0, 310.0]
            } else {
                [480.0, 275.0]
            };
            assert_eq!(self.position(), json!(position));
            let moves =
                expected.map_or_else(|| json!([]), |pad| json!([["jump", "r2", pad, true]]));
            assert_eq!(
                self.history(),
                moves,
                "{names}, bound={bound}, plain={plain}"
            );
        }
    }

    fn check_requested_pad(&self, advance: &mut dyn FnMut(u32)) {
        for client_only in [true, false] {
            for pads in ["Right", "Left,Right"] {
                self.start_jump(client_only);
                assert_eq!(self.position(), json!([480.0, 275.0]));
                self.call("flash.callGameFunction", json!(["land", pads]));
                self.set("world.bitWalk", json!(true));
                advance(2);
                assert_eq!(self.position(), json!([813.0, 310.0]));
                self.set("world.map.label", json!("r2"));
                self.set("world.bitWalk", json!(true));
                advance(42);
                assert_eq!(
                    self.history(),
                    json!([["jump", "r2", "Right", client_only]])
                );
                assert_eq!(self.get("world.map.scans"), 0);
            }
        }

        for plain in [true, false] {
            self.call("flash.callGameFunction0", json!(["enterMap"]));
            self.set("world.strFrame", json!("r2"));
            self.call(
                "flash.callGameFunction",
                json!(["land", "Left,Right", true, plain]),
            );
            self.call("skua.jumpCorrectRoom", json!(["r2", "Right"]));
            self.set("world.map.label", json!("r2"));
            self.set("world.bitWalk", json!(true));
            advance(44);
            assert_eq!(self.history(), json!([["jump", "r2", "Right", false]]));
            assert_eq!(self.position(), json!([813.0, 310.0]));
            assert_eq!(self.get("world.map.scans"), 0);
        }

        for (from, replace_pad, client_only) in [
            ("r1", false, false),
            ("r2", true, false),
            ("r2", false, false),
            ("r2", false, true),
        ] {
            self.call("flash.callGameFunction0", json!(["enterMap"]));
            self.set("world.strFrame", json!(from));
            self.call("flash.callGameFunction", json!(["land", "Right"]));
            self.set("world.map.Right.y", json!(200));
            self.call(
                "skua.jumpCorrectRoom",
                json!(["r2", "Right", true, client_only]),
            );
            assert_eq!(self.position(), json!([813.0, 200.0]));
            if replace_pad {
                self.call("flash.callGameFunction", json!(["land", "Right"]));
            } else {
                self.set("world.map.label", json!("r2"));
                self.set("world.map.Right.y", json!(310));
            }
            self.set("world.bitWalk", json!(true));
            advance(44);
            assert_eq!(self.position(), json!([813.0, 310.0]));
            assert_eq!(
                self.history(),
                json!([
                    ["jump", "r2", "Right", client_only],
                    ["jump", "r2", "Right", client_only]
                ])
            );
            assert_eq!(self.get("world.map.scans"), 0);
        }

        for client_only in [true, false] {
            self.start_jump(client_only);
            advance(4);
            self.call("flash.callGameFunction", json!(["land", "Left,Right"]));
            self.call("flash.callGameFunction", json!(["placePlayer", -5, 4]));
            self.set("world.bitWalk", json!(true));
            advance(44);
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.position(), json!([808.0, 314.0]));
            assert_eq!(self.get("world.map.scans"), 0);
        }
    }

    fn check_arrival_guards(&self, advance: &mut dyn FnMut(u32)) {
        for motion in ["world.myAvatar.pMC.walking", "world.myAvatar.pMC.steering"] {
            for playing in [false, true] {
                self.start_jump(false);
                self.call("flash.callGameFunction", json!(["land", "Right"]));
                self.call("flash.callGameFunction", json!(["placePlayer", 20, 0]));
                self.set("world.bitWalk", json!(true));
                self.set("world.map.playing", json!(playing));
                self.set(motion, json!(true));
                advance(2);
                self.set(motion, json!(false));
                self.set("world.map.playing", json!(false));
                advance(42);
                assert_eq!(self.history(), json!([]), "{motion}, playing={playing}");
                assert_eq!(self.position(), json!([833.0, 310.0]));
            }
        }

        for (gate, blocked, ready) in [
            ("world.bitWalk", json!(false), json!(true)),
            ("world.map.playing", json!(true), json!(false)),
            ("world.map.label", json!("Blank"), json!("r2")),
        ] {
            self.start_jump(false);
            advance(2);
            self.call("flash.callGameFunction", json!(["land", "Left,Right"]));
            self.set("world.bitWalk", json!(true));
            self.set(gate, blocked);
            advance(5);
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.position(), json!([480.0, 275.0]));
            self.set(gate, ready);
            advance(44);
            assert_eq!(self.history(), json!([["jump", "r2", "Right", false]]));
            assert_eq!(self.position(), json!([813.0, 310.0]));
        }

        self.call("flash.callGameFunction0", json!(["enterMap"]));
        self.call("skua.jumpCorrectRoom", json!(["r2", "None"]));
        self.call("flash.callGameFunction0", json!(["land"]));
        self.set("world.bitWalk", json!(true));
        advance(44);
        assert_eq!(self.history(), json!([["jump", "r2", "None", false]]));
        assert_eq!(self.position(), json!([480.0, 275.0]));
        assert_eq!(self.get("world.map.scans"), 0);

        for replacement in ["replaceWorld", "enterMap"] {
            self.start_jump(false);
            self.call("flash.callGameFunction0", json!(["land"]));
            self.set("world.bitWalk", json!(true));
            self.call("flash.callGameFunction0", json!([replacement]));
            advance(44);
            assert_eq!(self.history(), json!([]), "{replacement}");
            assert_eq!(self.position(), json!([480.0, 275.0]));
        }

        for field in ["world.strFrame", "world.strPad", "world.strMapName"] {
            self.start_jump(false);
            self.call("flash.callGameFunction0", json!(["land"]));
            self.set(field, json!("changed"));
            self.set("world.bitWalk", json!(true));
            advance(44);
            assert_eq!(self.history(), json!([]), "{field}");
            assert_eq!(self.position(), json!([480.0, 275.0]));
        }

        for (name, args, client_only) in [
            (
                "skua.jumpCorrectRoom",
                json!(["r2", "Right", false, true]),
                true,
            ),
            ("player.jump", json!(["r2", "Right"]), false),
        ] {
            self.start_jump(false);
            self.set("world.map.label", json!("r2"));
            self.set("world.bitWalk", json!(true));
            advance(2);
            self.call(name, args);
            self.call("flash.callGameFunction", json!(["land", "Right"]));
            self.set("world.bitWalk", json!(true));
            advance(44);
            assert_eq!(self.position(), json!([480.0, 275.0]));
            assert_eq!(
                self.history(),
                json!([["jump", "r2", "Right", client_only]])
            );
        }

        self.start_jump(false);
        self.call("skua.jumpCorrectRoom", json!(["r2", "Right", true, true]));
        self.call("flash.callGameFunction", json!(["land", "Right"]));
        self.set("world.bitWalk", json!(true));
        advance(44);
        assert_eq!(self.position(), json!([813.0, 310.0]));
        assert_eq!(
            self.history(),
            json!([["jump", "r2", "Right", true], ["jump", "r2", "Right", true]])
        );

        for (ready_after, pad) in [(0, "Right"), (24, "Left"), (44, "Left")] {
            self.start_jump(false);
            advance(ready_after);
            self.set("world.map.label", json!("r2"));
            self.set("world.bitWalk", json!(true));
            advance(44 - ready_after);
            self.call("flash.callGameFunction", json!(["land", pad]));
            advance(3);
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.position(), json!([480.0, 275.0]));
            if ready_after == 0 {
                assert_eq!(self.get("world.map.scans"), 40);
            }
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
        for (path, value) in [
            ("cDropsUI.invTree.length", json!(4)),
            ("cDropsUI.invTree.3", Json::Null),
        ] {
            self.set(path, value);
            let before = self.get("cDropsUI.invTree");
            assert_eq!(self.call("skua.rejectExcept", json!(["key"])), "false");
            assert_eq!(self.history(), json!([]));
            assert_eq!(self.get("cDropsUI.invTree"), before);
        }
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
            self.json_text("skua.findItemsByName", json!([items, "em"])),
            gem
        );
        assert_eq!(self.json_text("skua.findItemsById", json!([items, 1])), gem);
        let ring = self.call("skua.getShopItem", json!(["ring"]));
        assert_eq!(ring["sName"], "Ring");
        assert_eq!(self.call("skua.getShopItemByID", json!([14, -1])), ring);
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
        self.call("skua.buyItemByID", json!([14, 21]));
        self.call("skua.buyItemByName", json!(["ring", 3]));
        assert_eq!(self.history(), json!([["buy", 21], ["buy", 21, 3, 1]]));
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

    fn check_settings_restore(&self) {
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
        for name in ["skua.availableMonsters", "skua.getMonsters"] {
            assert_eq!(self.json_text(name, json!([])), json!([rat]));
        }
        self.check_auras();
        self.call("skua.untargetSelf", json!([]));
        assert_eq!(self.call("skua.attackMonsterID", json!([9])), "true");
        assert_eq!(self.call("skua.attackMonsterName", json!(["at"])), "true");
        assert_eq!(self.call("skua.attackPlayer", json!(["Guest"])), "true");
        assert_eq!(
            self.history(),
            json!([9, ["approach"], 9, ["approach"], "player", ["approach"]])
        );
        self.check_monster_choices();
        self.call("skua.infiniteRange", json!([]));
        assert_eq!(self.get("world.actions.active.1.range"), 20000);
        assert_eq!(self.call("skua.globalCooldownRemaining", json!([])), "0");
        assert_eq!(self.call("skua.skillCooldownRemaining", json!([1])), "0");
        assert_eq!(self.call("skua.useSkill", json!([1])), "true");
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
            self.set(position, away.clone());
            self.call("skua.magnetize", json!([]));
            assert_eq!(self.get(position), here);
        }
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
        for (name, query) in [
            ("skua.attackMonsterID", json!(52)),
            ("skua.attackMonsterName", json!("rat")),
            ("skua.attackMonsterName", json!("*")),
        ] {
            assert_eq!(self.call(name, json!([query])), "true");
            assert_eq!(self.history(), json!([9, ["approach"]]));
        }
        assert_eq!(self.call("skua.attackMonsterID", json!([8])), "false");
        assert_eq!(self.history(), json!([]));
        assert_eq!(
            self.json_text("skua.GetMonsterAuraByName", json!(["rat"])),
            json!([{"nam":"Weak","val":4}])
        );
        assert_eq!(self.get("world.monsters"), before);
    }

    fn check_monster_choices(&self) {
        let rat = |id, hp| {
            json!({
                "pMC":{}, "objData":{"MonID":52,"MonMapID":id,"strMonName":"Rat"},
                "dataLeaf":{"strFrame":"Enter","MonMapID":id,"intHP":hp,"intState":1}
            })
        };
        let mut away = rat(4, 1);
        away["dataLeaf"]["strFrame"] = json!("r2");
        self.set(
            "world.monsters",
            json!([
                away,
                rat(1, 0),
                rat(2, 80),
                rat(9, 20),
                rat(6, 20),
                rat(7, 50)
            ]),
        );
        for (name, query) in [
            ("skua.attackMonsterID", json!(52)),
            ("skua.attackMonsterName", json!("at")),
            ("skua.attackMonsterName", json!("*")),
        ] {
            assert_eq!(self.call(name, json!([query])), "true");
            assert_eq!(self.history(), json!([6, ["approach"]]));
        }
        assert_eq!(self.call("skua.attackMonsterID", json!([1])), "true");
        assert_eq!(self.history(), json!([1, ["approach"]]));
        self.call(
            "flash.callGameFunction",
            json!(["world.monsters.push", null]),
        );
        self.set("world.monTree.7", json!({"auras":[{"nam":"Fury","val":2}]}));
        assert_eq!(
            self.json_text("skua.GetMonsterAuraByName", json!(["RAT"])),
            json!([{"nam":"Fury","val":2}])
        );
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
        assert_eq!(self.call("skua.skillCooldownRemaining", json!([2])), "0");
        self.call("flash.callGameFunction", json!(["clearGlobalTimestamp"]));
        assert_eq!(self.call("skua.globalCooldownRemaining", json!([])), "0");
        assert_eq!(self.call("skua.skillCooldownRemaining", json!([2])), "0");
    }

    fn check_auras(&self) {
        let auras = self.call("skua.getSubjectAuras", json!(["Self"]));
        assert_eq!(auras[0]["cLeaf"], "cycle_");
        assert_eq!(auras[1]["val"], 1.0);
        assert_eq!(
            self.call("skua.rebuilduoTree", json!(["Hero"]))["auras"],
            auras
        );
        assert_eq!(self.call("skua.rebuildAuraArray", json!([auras])), auras);
        assert_eq!(
            self.json_text("skua.GetPlayerAura", json!(["Hero"]))[0]["val"],
            2.5
        );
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
        assert_eq!(
            self.json_text("skua.GetMonsterAuraByName", json!(["rat"])),
            weak
        );
        assert_eq!(
            self.call("skua.rebuildmonTree", json!([9]))["auras"][0]["nam"],
            "Weak"
        );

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
        let applied = self.call("skua.getSubjectAuras", json!(["Self"]));
        assert_eq!(applied.as_array().unwrap().len(), 2);
        assert_eq!(applied[0]["nam"], "Live");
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
        let remaining = self.call("skua.skillCooldownRemaining", json!([1]));
        let ms = remaining.as_str().unwrap().parse::<u32>().unwrap();
        assert!((29_000..=30_000).contains(&ms), "{ms}");
    }

    fn check_disconnect(&self) {
        self.call("flash.callGameFunction0", json!(["startCooldown"]));
        for field in [
            "world.myAvatar.dataLeaf.sta",
            "world.myAvatar.dataLeaf",
            "world.myAvatar",
        ] {
            self.set(field, Json::Null);
            self.check_fresh_cooldown();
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

    fn check_failed_cutscene(&self, skip: &'static str) {
        self.set("world.visible", json!(false));
        self.set("ui.visible", json!(false));
        self.set("world.mapLoadInProgress", json!(false));
        self.call(skip, json!([]));
        assert_eq!(self.history(), json!(["clear"]));
        assert_eq!(self.get("world.visible"), true);
        assert_eq!(self.get("ui.visible"), true);
    }

    fn check_effects(&self) {
        self.call("skua.disableDeathAd", json!([true]));
        assert_eq!(self.get("userPreference.data.bDeathAd"), false);
        self.call("skua.killLag", json!([true]));
        self.call("skua.skipCutscenes", json!([]));
        assert_eq!(self.get("world.visible"), false);
        self.call("skua.skipCutscenes", json!([]));
        assert_eq!(self.history(), json!(["clear"]));
        self.call("skua.killLag", json!([false]));
        for skip in ["skua.skipCutscenes", "settings.skipCutscenes"] {
            for (world, ui, loading) in [
                (false, true, false),
                (true, false, false),
                (false, false, true),
            ] {
                self.set("world.visible", json!(world));
                self.set("ui.visible", json!(ui));
                self.set("world.mapLoadInProgress", json!(loading));
                self.call(skip, json!([]));
                assert_eq!(self.history(), json!([]), "{skip}");
                assert_eq!(self.get("world.visible"), world);
                assert_eq!(self.get("ui.visible"), ui);
            }
        }
        self.check_failed_cutscene("skua.skipCutscenes");
        self.call("skua.hidePlayers", json!([true]));
        self.call("skua.hidePlayers", json!([false]));
        assert_eq!(self.history(), json!([["hide"], ["show"]]));
        self.call("skua.disableFX", json!([true]));
        assert!(self.get("world.myAvatar.rootClass.spFX").is_null());
        self.call("skua.disableFX", json!([false]));
        assert_eq!(self.get("world.myAvatar.rootClass.spFX"), "original");
    }
}
