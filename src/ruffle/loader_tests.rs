use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use ruffle_core::{
    Player, PlayerBuilder,
    backend::navigator::{
        ErrorResponse, NavigationMethod, NavigatorBackend, NullExecutor, NullSpawner, OwnedFuture,
        Request, SuccessResponse, fetch_path,
    },
    external::Value,
    indexmap::IndexMap,
    loader::Error,
    socket::{ConnectionState, SocketAction, SocketHandle},
    tag_utils::SwfMovie,
};
use url::{ParseError, Url};

struct GameFiles {
    spawner: NullSpawner,
    root: PathBuf,
}

impl NavigatorBackend for GameFiles {
    fn navigate_to_url(
        &self,
        _url: &str,
        _target: &str,
        _vars_method: Option<(NavigationMethod, IndexMap<String, String>)>,
    ) {
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        fetch_path(self, "GameFiles", request.url(), Some(&self.root))
    }

    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        Url::parse(url)
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.spawner.spawn_local(future);
    }

    fn pre_process_url(&self, url: Url) -> Url {
        url
    }

    fn connect_socket(
        &mut self,
        _host: String,
        _port: u16,
        _timeout: Duration,
        handle: SocketHandle,
        _receiver: Receiver<Vec<u8>>,
        sender: Sender<SocketAction>,
    ) {
        let _ = sender.try_send(SocketAction::Connect(handle, ConnectionState::Failed));
    }
}

fn frame(player: &mut Player) {
    player.run_frame();
    player.render();
}

fn renders(player: &mut Player) -> f64 {
    let Value::List(state) = player.call_internal_interface("fixture.state", []) else {
        panic!("the fixture game is not loaded");
    };
    let Value::Number(renders) = state[0] else {
        panic!("render count: {state:?}");
    };
    renders
}

fn shown(player: &mut Player) -> [String; 3] {
    let Value::List(state) = player.call_internal_interface("fixture.state", []) else {
        panic!("the fixture game is not loaded");
    };
    std::array::from_fn(|i| match &state[i + 1] {
        Value::String(text) => text.clone(),
        other => panic!("shown text: {other:?}"),
    })
}

fn call(player: &mut Player, callback: &str, args: impl IntoIterator<Item = Value>) {
    player.call_internal_interface(callback, args);
}

fn assert_idle(player: &mut Player) {
    let before = renders(player);
    for _ in 0..24 {
        frame(player);
    }
    call(player, "fixture.packet", []);
    frame(player);
    assert_eq!(renders(player), before, "an idle game must not be redrawn");
}

#[test]
fn custom_name_and_guild_survive_game_redraws_and_cost_nothing_while_unset() {
    let mut executor = NullExecutor::new();
    let bridge = crate::bridge::Bridge::default();
    let movie = SwfMovie::from_data(
        include_bytes!("../../assets/loader.swf"),
        "file:///mira/loader.swf".into(),
        None,
        None,
    )
    .unwrap();
    let player = PlayerBuilder::new()
        .with_movie(movie)
        .with_navigator(GameFiles {
            spawner: executor.spawner(),
            root: Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ruffle/fixtures"),
        })
        .with_external_interface(Box::new(bridge.clone()))
        .with_autoplay(true)
        .build();
    for _ in 0..100 {
        if bridge.loaded() {
            break;
        }
        executor.run();
        frame(&mut player.lock().unwrap());
    }
    assert!(
        bridge.loaded(),
        "the fixture game must finish loader initialization"
    );
    let player = &mut *player.lock().unwrap();
    frame(player);
    assert_eq!(shown(player), ["Player", "< Order >", "PLAYER"]);
    assert_idle(player);

    call(player, "settings.setCustomName", ["Hero".into()]);
    frame(player);
    assert_eq!(shown(player), ["Hero", "< Order >", "HERO"]);
    call(player, "settings.setCustomGuild", ["Guild".into()]);
    frame(player);
    assert_eq!(shown(player), ["Hero", "< Guild >", "HERO"]);

    call(player, "fixture.joinMap", []);
    frame(player);
    assert_eq!(shown(player), ["Hero", "< Guild >", "HERO"]);
    call(player, "fixture.joinMap", []);
    call(player, "fixture.packet", []);
    player.render();
    assert_eq!(shown(player), ["Hero", "< Guild >", "HERO"]);

    call(player, "settings.resetCustomName", []);
    frame(player);
    assert_eq!(shown(player), ["Player", "< Guild >", "PLAYER"]);
    call(player, "fixture.joinMap", []);
    frame(player);
    assert_eq!(shown(player), ["Player", "< Guild >", "PLAYER"]);

    call(player, "settings.resetCustomGuild", []);
    frame(player);
    assert_eq!(shown(player), ["Player", "< Order >", "PLAYER"]);
    assert_idle(player);

    call(player, "settings.setCustomGuild", ["".into()]);
    call(player, "fixture.joinMap", []);
    frame(player);
    assert_eq!(shown(player), ["Player", "", "PLAYER"]);
}
