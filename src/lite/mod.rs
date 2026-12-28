mod auth;
mod calls;
mod combat;
mod maps;
mod preferences;
mod transport;

use std::{rc::Rc, time::Duration};

use async_channel::{Receiver, Sender};
use mira_protocol::{
    map::MapFile,
    model::auth::{Account, Credentials, Refusal, Server},
    packet::world::{DUNGEON_MOVE, dungeon_move},
    state::{GameState, inventory::BankSnapshot},
    wire::{Message, XmlMessage, encode},
};
use serde_json::{Value as Json, json};
use tokio::{
    sync::{Notify, watch},
    time::{Instant, sleep_until},
};

use crate::{
    bridge::{BridgeError, Event, Format, GameAction, Response, Value, from_json},
    net::{Net, SocketEvent},
};
use combat::Combat;
use transport::{Incoming, Transport};

const GAME_VERSION: &str = "5.33";
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(PartialEq, Eq, Clone, Copy, Default)]
enum Phase {
    #[default]
    Offline,
    Authenticating,
    Selection,
    Connecting,
    Handshaking,
    LoggingIn,
    Joining,
    Character,
    Inventory,
    Ready,
}

impl Phase {
    fn connected(self) -> bool {
        !matches!(
            self,
            Self::Offline | Self::Authenticating | Self::Selection | Self::Connecting
        )
    }
}

enum Reply {
    Login(Result<Account, BridgeError>),
    Socket(SocketEvent),
    Bank(Result<Vec<Json>, BridgeError>),
    Map(u64, Option<MapFile>),
    Tick,
    Rearm,
}

pub(crate) struct Input(u64, Reply);

pub(crate) struct Client {
    net: Net,
    generation: u64,
    tx: Sender<Input>,
    rx: Receiver<Input>,
    rearm: Rc<Notify>,
    progress: watch::Sender<Result<(), BridgeError>>,
    phase: Phase,
    timeout: Option<Instant>,
    kicked: Option<Instant>,
    version: String,
    account: Option<Account>,
    server: Option<String>,
    io: Transport,
    combat: Combat,
    walk_speed: u32,
    house_replay: Option<preferences::HouseReplay>,
    arriving: bool,
    map_request: u64,
    loading_map: bool,
    loading_bank: Option<BankSnapshot>,
    bank_failure: Option<BridgeError>,
}

impl Client {
    pub(crate) fn new(net: Net) -> Self {
        let (tx, rx) = async_channel::bounded(64);
        Self {
            net,
            tx,
            rx,
            generation: 0,
            rearm: Rc::default(),
            progress: watch::channel(Ok(())).0,
            phase: Phase::Offline,
            version: GAME_VERSION.into(),
            account: None,
            server: None,
            timeout: None,
            kicked: None,
            io: Transport::default(),
            combat: Combat::default(),
            walk_speed: 8,
            house_replay: None,
            arriving: false,
            map_request: 0,
            loading_map: false,
            loading_bank: None,
            bank_failure: None,
        }
    }

    pub(crate) fn progress(&self) -> watch::Receiver<Result<(), BridgeError>> {
        self.progress.subscribe()
    }

    pub(crate) fn bank_error(&self) -> Option<BridgeError> {
        self.bank_failure.clone()
    }

    pub(crate) fn credentials(&self) -> Option<Credentials> {
        Some(self.account.as_ref()?.credentials.clone())
    }

    pub(crate) fn servers(&self) -> Vec<Server> {
        self.account
            .as_ref()
            .map(|account| account.servers.clone())
            .unwrap_or_default()
    }

    pub(crate) fn action_deadline(&self, action: GameAction) -> Option<Instant> {
        self.io.deadline(action)
    }

    fn set_walk_speed(&mut self, speed: u32) {
        self.walk_speed = if speed == 0 { 8 } else { speed };
        self.combat.set_walk_speed(speed);
    }

    pub(crate) fn send(&mut self, packet: String) -> Result<(), BridgeError> {
        self.io.send(packet)
    }

    fn phase(&mut self, phase: Phase) {
        self.phase = phase;
        self.timeout =
            (phase.connected() && phase != Phase::Ready).then(|| Instant::now() + JOIN_TIMEOUT);
        let _ = self.progress.send_replace(Ok(()));
    }

    fn retire(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.net.cancel();
        self.io.reset();
        self.combat = Combat::default();
        self.combat.set_walk_speed(self.walk_speed);
        self.server = None;
        self.house_replay = None;
        self.arriving = false;
        self.loading_map = false;
        self.loading_bank = None;
        self.bank_failure = None;
        self.phase(Phase::Offline);
        self.rearm.notify_one();
    }

    pub(crate) fn stop(&mut self) {
        self.retire();
        self.account = None;
    }

    fn connection(&mut self, status: &str) {
        self.io.events.push_back(Event::Connection {
            status: status.into(),
        });
    }

    pub(crate) fn fail(&mut self, error: BridgeError) {
        let connected = self.phase.connected();
        self.stop();
        let _ = self.progress.send_replace(Err(error));
        self.connection(if connected {
            "OnConnectionLost"
        } else {
            "OnConnectionFailed"
        });
    }

    fn submit(&self, future: impl Future<Output = Reply> + Send + 'static) {
        let generation = self.generation;
        let tx = self.tx.clone();
        self.net.spawn(async move {
            let _ = tx.send(Input(generation, future.await)).await;
        });
    }

    fn login(&mut self, username: String, password: String) {
        self.stop();
        self.phase(Phase::Authenticating);
        let reply = auth::login(&self.net, username, password);
        self.submit(async move { Reply::Login(reply.await) });
    }

    fn connect(&mut self, name: &str) -> Value {
        let Some(account) = self
            .account
            .as_ref()
            .filter(|_| self.phase == Phase::Selection)
        else {
            return from_json(json!({"status":"not-ready"}));
        };
        let server = match account.select(name) {
            Ok(server) => server,
            Err((Refusal::NotFound, message)) => {
                return from_json(json!({"status":"not-found","message":message}));
            }
            Err((reason, message)) => {
                return from_json(
                    json!({"status":"blocked","reason":reason.code(),"message":message}),
                );
            }
        };
        let Some((host, port)) = &server.address else {
            return from_json(json!({"status":"blocked","message":"Invalid game server address"}));
        };
        let (name, host, port) = (server.name.clone(), host.as_str().to_owned(), *port);
        self.retire();
        self.phase(Phase::Connecting);
        self.server = Some(name.clone());
        let generation = self.generation;
        let tx = self.tx.clone();
        self.net
            .connect(host, port, JOIN_TIMEOUT, self.io.open(), move |event| {
                let tx = tx.clone();
                async move {
                    tx.send(Input(generation, Reply::Socket(event)))
                        .await
                        .is_ok()
                }
            });
        from_json(json!({"status":"selected","serverName":name,"ok":true}))
    }

    fn load_bank(&mut self, game: &mut GameState) -> Result<(), BridgeError> {
        if self.loading_bank.is_some() || game.inventory.bank_loaded() {
            return Ok(());
        }
        let (Some(account), Some(id)) = (&self.account, game.world.char_id()) else {
            return Err(BridgeError::NotReady("bank.loadItems"));
        };
        self.bank_failure = None;
        self.loading_bank = Some(game.inventory.begin_bank_load());
        let reply = auth::bank(&self.net, account, id);
        self.submit(async move { Reply::Bank(reply.await) });
        Ok(())
    }

    fn load_map(&mut self, file: Option<&str>) {
        self.map_request += 1;
        let request = self.map_request;
        let load = file.and_then(|file| maps::load(&self.net, file));
        self.loading_map = load.is_some();
        if let Some(load) = load {
            self.submit(async move { Reply::Map(request, load.await) });
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.timeout
            .into_iter()
            .chain(self.combat.deadline().map(Instant::from_std))
            .min()
    }

    // Take only a receiver and a deadline across await. Script calls can change both
    // the connection generation and combat timers while the driver is parked.
    pub(crate) fn wait(&self) -> impl Future<Output = Input> + use<> {
        let rx = self.rx.clone();
        let generation = self.generation;
        let rearm = self.rearm.clone();
        let deadline = self.deadline();
        async move {
            // A full socket queue must still let script calls and Stop reach the tab.
            if !rx.is_empty() {
                tokio::task::yield_now().await;
            }
            tokio::select! {
                message = rx.recv() => message.expect("the tab owns a sender"),
                _ = rearm.notified() => Input(generation, Reply::Rearm),
                _ = async { if let Some(at) = deadline { sleep_until(at).await } }, if deadline.is_some() => Input(generation,Reply::Tick),
            }
        }
    }

    pub(crate) fn receive(
        &mut self,
        Input(generation, reply): Input,
        game: &mut GameState,
    ) -> Result<(), BridgeError> {
        if generation != self.generation {
            return Ok(());
        }
        match reply {
            Reply::Login(result) => {
                self.account = Some(result?);
                self.phase(Phase::Selection);
            }
            Reply::Bank(result) => {
                let Some(snapshot) = self.loading_bank.take() else {
                    return Ok(());
                };
                match result {
                    Ok(rows) => game.inventory.finish_bank_load(snapshot, &rows),
                    Err(error) => {
                        game.inventory.cancel_bank_load(snapshot);
                        self.bank_failure = Some(error);
                    }
                }
                let _ = self.progress.send_replace(Ok(()));
            }
            Reply::Map(request, file) if request == self.map_request => {
                self.loading_map = false;
                game.world.map_file = file;
                let _ = self.progress.send_replace(Ok(()));
            }
            Reply::Map(..) | Reply::Rearm => {}
            Reply::Tick => {
                if self.timeout.is_some_and(|at| at <= Instant::now()) {
                    return Err(BridgeError::Native(
                        "The game server timed out while joining.".into(),
                    ));
                }
                self.combat
                    .tick(&mut game.world, |packet| self.io.send(packet))?;
            }
            Reply::Socket(event) => match event {
                SocketEvent::Connected => {
                    self.phase(Phase::Handshaking);
                    self.connection("OnConnection");
                    self.io.write(encode::VERSION_CHECK)?;
                }
                SocketEvent::Data(bytes) => self.io.read(&bytes)?,
                SocketEvent::Closed => {
                    return Err(BridgeError::Native(
                        "The game server closed the connection.".into(),
                    ));
                }
                SocketEvent::TimedOut | SocketEvent::Failed => {
                    return Err(BridgeError::Native(
                        "Couldn’t connect to the game server.".into(),
                    ));
                }
            },
        }
        Ok(())
    }

    fn xml(&mut self, game: &mut GameState, xml: XmlMessage) -> Result<(), BridgeError> {
        match xml.action.as_str() {
            "apiOK" if self.phase == Phase::Handshaking => {
                let account = self.account.as_ref().ok_or(BridgeError::Stopped)?;
                let packet = encode::login(account.character(), &self.version, account.token());
                self.io.write(&packet)?;
                self.phase(Phase::LoggingIn);
            }
            "apiKO" | "logKO" | "logout" => {
                return Err(BridgeError::Native(
                    "The game server ended the session.".into(),
                ));
            }
            "uER" => {
                if let Some(user) = xml.user
                    && let Some(name) = user.name
                {
                    game.world.enter_player(user.id, &name);
                    if let Some(area) = game.world.area()
                        && !self.arriving
                        && game.world.player_id() != Some(user.id)
                    {
                        self.send(encode::retrieve_user_datas(area, &[user.id]))?;
                    }
                }
            }
            "userGone" => {
                if let Some(user) = xml.user {
                    game.world.leave_player(user.id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn next_event(
        &mut self,
        game: &mut GameState,
    ) -> Result<Option<Event>, BridgeError> {
        loop {
            let message = match self.io.next() {
                Some(Incoming::Event(event)) => return Ok(Some(event)),
                Some(Incoming::Message(message)) => message,
                None => return Ok(None),
            };
            let packet = match message {
                Message::Xml(xml) => {
                    self.xml(game, xml)?;
                    continue;
                }
                Message::Json(json) => Response::native(Format::Json, json.cmd, json.data),
                Message::Xt(xt) => {
                    Response::native(Format::Str, xt.cmd().to_owned(), xt.into_body())
                }
            };
            return Ok(Some(Event::ExtensionResponse { packet }));
        }
    }

    fn entered(&mut self, game: &mut GameState) -> Result<(), BridgeError> {
        let world = &mut game.world;
        let (Some(area), Some(me), Some((_, cell, pad))) =
            (world.area(), world.player_id(), world.location())
        else {
            return Err(BridgeError::Native(
                "The game server sent an incomplete room.".into(),
            ));
        };
        self.arriving = false;
        self.send(encode::move_to_cell(area, cell, pad))?;
        if self.phase == Phase::Joining {
            self.phase(Phase::Character);
            self.send(encode::retrieve_user_data(area, me))?;
        }
        Combat::entered(world, |packet| self.io.send(packet))?;
        let _ = self.progress.send_replace(Ok(()));
        Ok(())
    }

    pub(crate) fn observe(
        &mut self,
        game: &mut GameState,
        cmd: &str,
        body: &Json,
    ) -> Result<(), BridgeError> {
        self.combat.observe(&mut game.world, cmd, body);
        match cmd {
            "loginResponse" if self.phase == Phase::LoggingIn => {
                if game.world.player_id().is_none() {
                    if let Some(version) = body[5].as_str().and_then(required_version) {
                        self.version = version.into();
                        return Err(BridgeError::Native(format!(
                            "The game now requires version {version}. Sign in again to use it."
                        )));
                    }
                    return Err(auth::rejection(
                        body[5].as_str(),
                        "The game server rejected this login.",
                    ));
                }
                self.phase(Phase::Joining);
                self.send(encode::first_join())?;
            }
            "logoutWarning" => {
                let seconds = body[3]
                    .as_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(60);
                self.kicked = Some(Instant::now() + Duration::from_secs(seconds.min(60)));
            }
            "gtc" => {
                if let (Some(cell), Some(pad)) = (body[2].as_str(), body[3].as_str()) {
                    self.combat
                        .jump(&mut game.world, cell, pad, false, |packet| {
                            self.io.send(packet)
                        })?;
                }
            }
            DUNGEON_MOVE if dungeon_move(body).is_some() => {
                self.combat.changed_cell();
                Combat::entered(&mut game.world, |packet| self.io.send(packet))?;
            }
            "moveToArea" => {
                self.house_replay = preferences::HouseReplay::expected(&game.world, body);
                if game.world.area().is_none() || game.world.map.is_empty() {
                    return Err(BridgeError::Native(
                        "The game server sent an incomplete room.".into(),
                    ));
                }
                self.arriving = true;
                self.load_map(body["strMapFileName"].as_str());
                let _ = self.progress.send_replace(Ok(()));
            }
            "server"
                if self.arriving
                    && body[2]
                        .as_str()
                        .is_some_and(|s| s.starts_with("You joined ")) =>
            {
                self.entered(game)?
            }
            "initUserData" | "initUserDatas"
                if self.phase == Phase::Character && game.world.character.initialized =>
            {
                if let (Some(area), Some(id)) = (game.world.area(), game.world.player_id()) {
                    self.phase(Phase::Inventory);
                    self.send(encode::retrieve_inventory(area, id))?;
                }
            }
            "loadInventoryBig" if self.phase == Phase::Inventory && game.inventory.loaded() => {
                self.phase(Phase::Ready)
            }
            _ => {}
        }
        Ok(())
    }
}

fn required_version(message: &str) -> Option<&str> {
    let (_, version) = message.split_once("requires AQW game version ")?;
    let version = version
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?
        .trim_end_matches('.');
    (!version.is_empty() && version.len() <= 16).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::PlayerNetwork;
    use mira_protocol::{
        EntityId,
        map::{Cell, Pad},
    };

    fn offline_client() -> Client {
        let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
        Client::new(network.open(tokio::runtime::Handle::current()).unwrap())
    }

    fn room(area: i32) -> Json {
        json!({"areaId":area,"strMapName":"cave","strMapFileName":"Cave/Fixture.swf",
            "uoBranch":[{"entID":"7","uoName":"hero","strFrame":"Vault","strPad":"Left"}]})
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_level_display_cannot_change_server_progress() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        let now = Instant::now().into_std();
        game.apply(
            "loginResponse",
            &json!(["loginResponse", "-1", "true", "7", "Hero"]),
            now,
        );
        game.apply("moveToArea", &room(42), now);
        game.apply("levelUp", &json!({"intLevel":30,"intExpToLevel":1200}), now);
        let replay = |body| {
            [
                Value::String(json!({"t":"xt","b":{"r":-1,"o":body}}).to_string()),
                Value::String("json".into()),
            ]
        };
        let mut display = json!({"cmd":"levelUp","intExpToLevel":"0","intLevel":100});
        assert_eq!(
            client.call(
                &mut game,
                "flash.sendClientPacket",
                &replay(display.clone())
            ),
            Some(Ok(Value::Undefined))
        );
        display["xp"] = json!(5);
        assert_eq!(
            client.call(&mut game, "flash.sendClientPacket", &replay(display)),
            None
        );
        assert_eq!(game.world.me().unwrap().level, Some(30));
        assert_eq!(game.world.character.experience_to_level, Some(1200));
        assert!(out.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_cached_map_cannot_skip_the_character_and_inventory_phases() {
        use mira_protocol::model::auth::Readiness;
        let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
        let mut client = Client::new(network.open(tokio::runtime::Handle::current()).unwrap());
        let mut game = GameState::default();
        let _out = client.io.open();
        game.world.identify(EntityId(7), "Hero");
        let house = json!({
            "areaId":42,"strMapName":"house","strMapFileName":"House.swf","houseData":{"unm":"hero"},
            "uoBranch":[{"entID":"7","uoName":"hero","strFrame":"Vault","strPad":"Left"}]
        });
        game.apply("moveToArea", &house, Instant::now().into_std());
        client.house_replay = preferences::HouseReplay::expected(&game.world, &house);
        client.phase(Phase::Joining);
        client.entered(&mut game).unwrap();
        let house_packet = |body: Json| {
            [
                Value::String(json!({"t":"xt","b":{"r":-1,"o":body}}).to_string()),
                Value::String("json".into()),
            ]
        };
        let replay = json!({
            "cmd":"moveToArea","areaName":"house","uoBranch":house["uoBranch"],
            "strMapFileName":house["strMapFileName"],"intType":"1","monBranch":[],
            "houseData":{"unm":"Skua user"},"sExtra":"","areaId":42,"strMapName":"house"
        });
        assert_eq!(
            client.call(
                &mut game,
                "flash.sendClientPacket",
                &house_packet(replay.clone())
            ),
            Some(Ok(Value::Undefined))
        );
        assert_eq!(game.world.house.as_deref(), Some("hero"));
        for (path, value) in [
            ("/areaId", json!(7)),
            ("/uoBranch/0/strFrame", json!("Enter")),
            ("/houseData/unm", json!("Another player")),
        ] {
            let mut changed = replay.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert_eq!(
                client.call(&mut game, "flash.sendClientPacket", &house_packet(changed)),
                None,
                "{path}"
            );
        }
        assert_eq!(client.readiness(), Readiness::Connected);
        assert_eq!(
            client.call(&mut game, "world.getJumpChoices", &[Value::Bool(true)]),
            Some(Ok(Value::Object(Default::default())))
        );
        for (cmd, data, phase) in [
            (
                "initUserData",
                json!({"uid":7,"data":{"CharID":4242}}),
                Readiness::InWorld,
            ),
            ("loadInventoryBig", json!({"items":[]}), Readiness::Ready),
        ] {
            game.apply(cmd, &data, Instant::now().into_std());
            client.observe(&mut game, cmd, &data).unwrap();
            assert_eq!(client.readiness(), phase);
        }
        assert_eq!(
            client.call(
                &mut game,
                "flash.callGameFunction0",
                &[Value::String("world.isMyHouse".into())]
            ),
            Some(Ok(Value::String("true".into())))
        );
        client
            .send(encode::transfer_to(
                mira_protocol::AreaId(42),
                "Hero",
                "battleon",
                "Enter",
                "Spawn",
            ))
            .unwrap();
        let lock = |client: &mut Client, game: &mut GameState| {
            let value = client
                .call(
                    game,
                    "flash.getGameObject",
                    &[Value::String("world.lock.tfer".into())],
                )
                .unwrap()
                .unwrap();
            let Value::String(s) = value else { panic!() };
            serde_json::from_str::<Json>(&s).unwrap()
        };
        let active = lock(&mut client, &mut game);
        assert!(active["ts"].as_i64().unwrap() > 0);
        assert_eq!(active["cd"], 3000);
        tokio::time::advance(Duration::from_millis(3000)).await;
        assert_eq!(lock(&mut client, &mut game)["ts"], 0);
    }

    #[tokio::test(start_paused = true)]
    async fn corebots_actions_observe_the_same_cooldowns_as_script_actions() {
        use mira_protocol::{AreaId, ItemId, QuestId, ShopId, ShopItemId};
        let mut client = offline_client();
        let _out = client.io.open();
        let mut game = GameState::default();
        client.phase(Phase::Ready);
        let area = AreaId(42);
        game.apply(
            "moveToArea",
            &json!({"areaId":42}),
            Instant::now().into_std(),
        );
        game.apply(
            "loadInventoryBig",
            &json!({"items":[]}),
            Instant::now().into_std(),
        );
        for (packet, args) in [
            (
                encode::buy_item(area, ItemId(5), ShopId(7), ShopItemId(9), 1),
                json!(["world.sendBuyItemRequestWithQuantity", {"accept":1,"iSel":{"ItemID":5},"iQty":1}]),
            ),
            (
                encode::try_quest_complete(area, QuestId(2), None, 1),
                json!(["world.tryQuestComplete", 2, -1, false, 1]),
            ),
        ] {
            let Value::List(args) = from_json(args) else {
                unreachable!()
            };
            client.loading_map = true;
            assert_eq!(
                client.call(&mut game, "flash.callGameFunction", &args),
                Some(Ok(Value::from("null")))
            );
            client.loading_map = false;
            client.send(packet).unwrap();
            assert_eq!(
                client.call(&mut game, "flash.callGameFunction", &args),
                Some(Ok(Value::from("null")))
            );
            tokio::time::advance(Duration::from_millis(1250)).await;
            assert_eq!(
                client.call(&mut game, "flash.callGameFunction", &args),
                None
            );
        }
    }

    #[tokio::test]
    async fn forced_moves_update_the_cell_and_only_gtc_needs_an_acknowledgement() {
        let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
        let mut client = Client::new(network.open(tokio::runtime::Handle::current()).unwrap());
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        game.apply(
            "moveToArea",
            &json!({"areaId":42,"strMapName":"cave",
                "uoBranch":[{"entID":9,"strUsername":"Friend","strFrame":"r3"}]}),
            Instant::now().into_std(),
        );
        game.world.target = Some(mira_protocol::MonMapId(1));
        client
            .observe(&mut game, "gtc", &json!(["gtc", "42", "r2", "Left"]))
            .unwrap();
        assert_eq!(game.world.location(), Some(("cave", "r2", "Left")));
        assert_eq!(game.world.target, None);
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%moveToCell%42%r2%Left%\0");
        for (success, expected) in [("false", "r2"), ("true", "r3")] {
            let body = json!([DUNGEON_MOVE, "42", success, "r3,Right"]);
            game.apply(DUNGEON_MOVE, &body, Instant::now().into_std());
            client.observe(&mut game, DUNGEON_MOVE, &body).unwrap();
            assert!(game.world.here(expected));
        }
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%retrieveUserDatas%42%9%\0");
        assert!(out.is_empty());

        let bad_room = json!({"areaId":null,"strMapName":"other"});
        game.apply("moveToArea", &bad_room, Instant::now().into_std());
        assert!(client.observe(&mut game, "moveToArea", &bad_room).is_err());
        assert!(!client.arriving);
        assert!(game.world.location().is_none());
    }

    #[tokio::test]
    async fn late_http_and_socket_replies_cannot_change_the_current_room_or_character() {
        let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
        let mut client = Client::new(network.open(tokio::runtime::Handle::current()).unwrap());
        let mut game = GameState::default();
        let generation = client.generation;
        client.retire();
        for reply in [Reply::Bank(Ok(vec![])), Reply::Socket(SocketEvent::Closed)] {
            client.receive(Input(generation, reply), &mut game).unwrap();
        }
        assert!(!game.inventory.bank_loaded());

        game.world.identify(EntityId(7), "hero");
        let area = json!({"areaId":42,"strMapName":"cave"});
        game.apply("moveToArea", &area, Instant::now().into_std());
        let previous = client.map_request;
        client.load_map(None);
        let map = || MapFile {
            cells: vec![Cell {
                name: "Enter".into(),
                pads: vec![Pad {
                    name: "Spawn".into(),
                    x: 127,
                    y: 303,
                }],
            }],
        };
        let me = |game: &GameState| game.world.position(game.world.me().unwrap());
        let current = client.generation;
        let reply = |request| Input(current, Reply::Map(request, Some(map())));
        client.receive(reply(previous), &mut game).unwrap();
        assert_eq!(me(&game), None);
        client
            .receive(reply(client.map_request), &mut game)
            .unwrap();
        assert_eq!(me(&game), Some((127, 303)));
        game.world.walk(345, 280);
        assert_eq!(me(&game), Some((345, 280)));
        game.apply("moveToArea", &area, Instant::now().into_std());
        assert_eq!(me(&game), None);
    }
}
