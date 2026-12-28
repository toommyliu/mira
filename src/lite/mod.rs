mod auth;
mod calls;
mod combat;
mod maps;
mod preferences;
mod transport;

use std::{rc::Rc, time::Duration};

use async_channel::{Receiver, Sender};
use mira_protocol::{
    AreaId,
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
use url::Url;

use crate::{
    bridge::{BridgeError, Event, Format, GameAction, Response, Value, from_json},
    net::{Net, SocketEvent},
};
use combat::Combat;
use transport::{Incoming, Transport};

const GAME_VERSION: &str = "5.33";
// Leave time to return to server selection before the ten-second sign-in wait ends.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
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
        matches!(
            self,
            Self::LoggingIn | Self::Joining | Self::Character | Self::Inventory | Self::Ready
        )
    }
}

enum Reply {
    Login(Result<Account, BridgeError>),
    Socket(SocketEvent),
    Bank(Result<Vec<Json>, BridgeError>),
    Map(u64, Result<MapFile, maps::LoadError>),
    Tick,
    Rearm,
}

enum MapState {
    Empty,
    Loading {
        retry_by: Option<Instant>,
        task: tokio::task::AbortHandle,
    },
    Entered,
    Failed(BridgeError),
}

impl Drop for MapState {
    fn drop(&mut self) {
        if let Self::Loading { task, .. } = self {
            task.abort();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MapLoad {
    Entry,
    Reload,
    Retry(Instant),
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
    map: MapState,
    map_url: Option<Url>,
    map_request: u64,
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
            map: MapState::Empty,
            map_url: None,
            map_request: 0,
            loading_bank: None,
            bank_failure: None,
        }
    }

    pub(crate) fn progress(&self) -> watch::Receiver<Result<(), BridgeError>> {
        self.progress.subscribe()
    }

    pub(crate) fn map_revision(&self) -> Option<u64> {
        matches!(self.map, MapState::Entered).then_some(self.map_request)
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
        self.timeout = match phase {
            Phase::Connecting => Some(Instant::now() + CONNECT_TIMEOUT),
            Phase::Handshaking => self.timeout,
            Phase::LoggingIn | Phase::Joining | Phase::Character | Phase::Inventory => {
                Some(Instant::now() + JOIN_TIMEOUT)
            }
            _ => None,
        };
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
        self.map = MapState::Empty;
        self.map_url = None;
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

    fn report_failure(&mut self, status: &str, error: BridgeError) {
        let _ = self.progress.send_replace(Err(error));
        self.connection(status);
    }

    pub(crate) fn fail(&mut self, error: BridgeError) {
        let status = if self.phase.connected() {
            "OnConnectionLost"
        } else {
            "OnConnectionFailed"
        };
        self.stop();
        self.report_failure(status, error);
    }

    fn socket_failed(&mut self, message: &str) -> Result<(), BridgeError> {
        let error = BridgeError::Native(message.into());
        // Until we send the game login, a transport failure leaves the HTTP grant usable.
        if !matches!(self.phase, Phase::Connecting | Phase::Handshaking)
            || self.account.is_none()
            || self.kicked.is_some()
        {
            return Err(error);
        }
        self.retire();
        self.phase(Phase::Selection);
        self.report_failure("OnConnectionFailed", error);
        Ok(())
    }

    fn write_handshake(&self, packet: &str) -> Result<bool, BridgeError> {
        match self.io.write(packet) {
            Ok(()) => Ok(true),
            // The socket task queues its final replies and Closed before dropping
            // the writer. Process them in order in case the server refused login.
            Err(BridgeError::Stopped) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn submit(
        &self,
        future: impl Future<Output = Reply> + Send + 'static,
    ) -> tokio::task::AbortHandle {
        let generation = self.generation;
        let tx = self.tx.clone();
        self.net.spawn(async move {
            let _ = tx.send(Input(generation, future.await)).await;
        })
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
            .connect(host, port, CONNECT_TIMEOUT, self.io.open(), move |event| {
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

    fn load_map(&mut self, game: &mut GameState, load: MapLoad) -> Result<(), BridgeError> {
        if load == MapLoad::Reload {
            game.world.map_file = None;
            game.world.target = None;
            self.combat.changed_cell();
        }
        let Some(url) = self.map_url.clone() else {
            return self.map_failed(BridgeError::Native(
                "The game server sent an invalid map file name.".into(),
            ));
        };
        self.map_request += 1;
        let request = self.map_request;
        let (deadline, retry_by) = match load {
            MapLoad::Retry(deadline) => (deadline, None),
            MapLoad::Entry | MapLoad::Reload => {
                let deadline = Instant::now() + maps::DOWNLOAD_LIMIT;
                let _ = self.progress.send_replace(Ok(()));
                (deadline, Some(deadline))
            }
        };
        let fetch = maps::load(&self.net, url, load != MapLoad::Entry, deadline);
        self.map = MapState::Loading {
            retry_by,
            task: self.submit(async move { Reply::Map(request, fetch.await) }),
        };
        Ok(())
    }

    pub(crate) fn failed_map(&self) -> bool {
        self.phase == Phase::Ready && matches!(self.map, MapState::Failed(_))
    }

    pub(crate) fn reloadable_room(&self, game: &GameState) -> Option<(u64, AreaId)> {
        if self.phase != Phase::Ready
            || matches!(self.map, MapState::Empty)
            || self.map_url.is_none()
            || !game.world.has_landing()
        {
            return None;
        }
        Some((self.generation, game.world.area()?))
    }

    fn reload_map(&mut self, game: &mut GameState) -> Result<(), BridgeError> {
        if self.reloadable_room(game).is_none() {
            return Err(BridgeError::NotReady("world.reload"));
        }
        self.load_map(game, MapLoad::Reload)
    }

    fn map_failed(&mut self, error: BridgeError) -> Result<(), BridgeError> {
        self.map = MapState::Failed(error.clone());
        if self.phase != Phase::Ready {
            return Err(error);
        }
        // A failed transfer must wake waiters without discarding a live character.
        let _ = self.progress.send_replace(Err(error));
        Ok(())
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
                self.kicked = self.kicked.filter(|until| *until > Instant::now());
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
            Reply::Map(request, result) if request == self.map_request => {
                let MapState::Loading { retry_by, .. } = self.map else {
                    return Ok(());
                };
                match (result, retry_by) {
                    (Ok(file), _) => self.entered(game, file)?,
                    (Err(error), Some(by)) if error.retryable() && Instant::now() < by => {
                        self.load_map(game, MapLoad::Retry(by))?;
                    }
                    (Err(error), _) => {
                        self.map_failed(BridgeError::Native(error.to_string()))?;
                    }
                }
            }
            Reply::Map(..) | Reply::Rearm => {}
            Reply::Tick => {
                if self.timeout.is_some_and(|at| at <= Instant::now()) {
                    return self.socket_failed("The game server timed out while joining.");
                }
                self.combat
                    .tick(&mut game.world, |packet| self.io.send(packet))?;
            }
            Reply::Socket(event) => match event {
                SocketEvent::Connected => {
                    self.phase(Phase::Handshaking);
                    self.write_handshake(encode::VERSION_CHECK)?;
                }
                SocketEvent::Data(bytes) => self.io.read(&bytes)?,
                SocketEvent::Closed => {
                    return self.socket_failed("The game server closed the connection.");
                }
                SocketEvent::TimedOut | SocketEvent::Failed => {
                    return self.socket_failed("Couldn’t connect to the game server.");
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
                if self.write_handshake(&packet)? {
                    self.phase(Phase::LoggingIn);
                    self.connection("OnConnection");
                }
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
                        && matches!(self.map, MapState::Entered)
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

    fn entered(&mut self, game: &mut GameState, file: MapFile) -> Result<(), BridgeError> {
        let world = &mut game.world;
        // A player update can change the destination while the SWF is loading.
        let (Some(area), Some(me)) = (
            world.area(),
            world.me().filter(|me| {
                [&me.cell, &me.pad]
                    .into_iter()
                    .all(|s| !s.trim().is_empty() && !s.contains(['%', '\0']))
            }),
        ) else {
            return Err(BridgeError::Native(
                "The game server sent an incomplete room.".into(),
            ));
        };
        self.send(encode::move_to_cell(area, &me.cell, &me.pad))?;
        if self.phase == Phase::Joining {
            self.send(encode::retrieve_user_data(area, me.id))?;
        }
        self.combat.reset_spawn_point();
        Combat::entered(world, |packet| self.io.send(packet))?;
        world.map_file = Some(file);
        self.map = MapState::Entered;
        if self.phase == Phase::Joining {
            self.phase(Phase::Character);
        } else {
            let _ = self.progress.send_replace(Ok(()));
        }
        Ok(())
    }

    pub(crate) fn observe(
        &mut self,
        game: &mut GameState,
        cmd: &str,
        body: &Json,
    ) -> Result<(), BridgeError> {
        self.combat
            .observe(&mut game.world, cmd, body, |packet| self.io.send(packet))?;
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
            DUNGEON_MOVE if dungeon_move(body).is_some() => {
                self.combat.changed_cell();
                if game.world.map_file.is_some() {
                    Combat::entered(&mut game.world, |packet| self.io.send(packet))?;
                }
            }
            "moveToArea" => {
                self.house_replay = preferences::HouseReplay::expected(&game.world, body);
                self.map = MapState::Empty;
                self.map_url = None;
                if !game.world.has_landing() || game.world.map.trim().is_empty() {
                    return Err(BridgeError::Native(
                        "The game server sent an incomplete room.".into(),
                    ));
                }
                self.map_url = maps::url(&self.net, &body["strMapFileName"]);
                self.load_map(game, MapLoad::Entry)?;
            }
            "reloadmap"
                if game.world.has_landing()
                    && body["sName"].as_str() == Some(game.world.map.as_str()) =>
            {
                self.map_url = maps::url(&self.net, &body["sFileName"]);
                self.load_map(game, MapLoad::Reload)?;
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
        model::auth::Readiness,
    };

    fn offline_client() -> Client {
        let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
        Client::new(network.open(tokio::runtime::Handle::current()).unwrap())
    }

    fn observe(
        client: &mut Client,
        game: &mut GameState,
        cmd: &str,
        body: &Json,
    ) -> Result<(), BridgeError> {
        game.apply(cmd, body, Instant::now().into_std());
        client.observe(game, cmd, body)
    }

    fn room(area: i32) -> Json {
        json!({"areaId":area,"strMapName":"cave","strMapFileName":"Cave/Fixture.swf",
            "uoBranch":[{"entID":"7","uoName":"hero","strFrame":"Vault","strPad":"Left"}]})
    }

    fn map_reply(client: &Client) -> Input {
        let file = MapFile {
            cells: vec![Cell {
                name: "Vault".into(),
                pads: vec![Pad {
                    name: "Left".into(),
                    x: 127,
                    y: 303,
                }],
            }],
        };
        Input(client.generation, Reply::Map(client.map_request, Ok(file)))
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
        let mut client = offline_client();
        let mut game = GameState::default();
        let out = client.io.open();
        client.phase(Phase::LoggingIn);
        observe(
            &mut client,
            &mut game,
            "loginResponse",
            &json!(["loginResponse", "-1", "true", "7", "Hero"]),
        )
        .unwrap();
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%firstJoin%1%\0");
        let mut house = room(42);
        house["strMapName"] = json!("house");
        house["houseData"] = json!({"unm":"hero"});
        observe(&mut client, &mut game, "moveToArea", &house).unwrap();
        assert!(out.is_empty());
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Vault%Left%\0"
        );
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%retrieveUserData%42%7%\0");
        observe(
            &mut client,
            &mut game,
            "initUserDatas",
            &json!({"a":[{"uid":9,"data":{"CharID":99}}]}),
        )
        .unwrap();
        assert!(out.is_empty());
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
            observe(&mut client, &mut game, cmd, &data).unwrap();
            assert_eq!(client.readiness(), phase);
        }
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%retrieveInventory%42%7%\0");
        assert!(out.is_empty());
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
            client.map_url = maps::url(&client.net, &json!("Cave/Fixture.swf"));
            client.load_map(&mut game, MapLoad::Entry).unwrap();
            assert_eq!(
                client.call(&mut game, "flash.callGameFunction", &args),
                Some(Ok(Value::from("null")))
            );
            client.map = MapState::Entered;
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
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        game.apply(
            "moveToArea",
            &json!({"areaId":42,"strMapName":"cave",
                "uoBranch":[{"entID":9,"strUsername":"Friend","strFrame":"r3"}]}),
            Instant::now().into_std(),
        );
        game.world.map_file = Some(MapFile { cells: vec![] });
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
        assert!(matches!(client.map, MapState::Empty));
        assert!(game.world.location().is_none());
    }

    #[tokio::test]
    async fn an_incomplete_self_leaf_cannot_start_entry() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        client.phase(Phase::Joining);
        assert!(observe(&mut client, &mut game, "moveToArea", &room(42)).is_err());
        for branch in [
            json!([]),
            json!([{"entID":9,"strFrame":"Enter","strPad":"Spawn"}]),
            json!([{"entID":7,"strFrame":"Vault"}]),
            json!([{"entID":7,"strFrame":"Vault","strPad":"%"}]),
        ] {
            let mut game = GameState::default();
            game.world.identify(EntityId(7), "Hero");
            let mut area = room(42);
            area["uoBranch"] = branch;
            assert!(observe(&mut client, &mut game, "moveToArea", &area).is_err());
            observe(
                &mut client,
                &mut game,
                "server",
                &json!(["server", "-1", "You joined cave"]),
            )
            .unwrap();
            client.receive(map_reply(&client), &mut game).unwrap();
            assert_eq!(client.readiness(), Readiness::Connected);
            assert!(game.world.map_file.is_none());
        }
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn the_first_map_can_retry_and_enter_the_updated_cell_on_the_same_socket() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let network = PlayerNetwork::offline(server.local_addr().unwrap());
        let mut client = Client::new(network.open(tokio::runtime::Handle::current()).unwrap());
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Joining);
        let generation = client.generation;
        let mut area = room(42);
        area["uoBranch"][0]["strFrame"] = json!("Enter");
        area["uoBranch"][0]["strPad"] = json!("Spawn");
        observe(&mut client, &mut game, "moveToArea", &area).unwrap();
        let (_stalled, _) = tokio::time::timeout(Duration::from_secs(2), server.accept())
            .await
            .unwrap()
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(5)).await;
        tokio::task::yield_now().await;
        assert!(
            client.rx.is_empty(),
            "a slower shared request can still finish"
        );
        let timeout = client.rx.recv().await.unwrap();
        assert!(matches!(
            &timeout.1,
            Reply::Map(_, Err(maps::LoadError::Timeout))
        ));
        client.receive(timeout, &mut game).unwrap();
        assert!(matches!(
            client.map,
            MapState::Loading { retry_by: None, .. }
        ));
        tokio::time::resume();
        observe(
            &mut client,
            &mut game,
            "gtc",
            &json!(["gtc", "42", "r2", "Right"]),
        )
        .unwrap();
        assert_eq!(game.world.location(), Some(("cave", "r2", "Right")));
        assert!(out.is_empty());
        observe(
            &mut client,
            &mut game,
            "uotls",
            &json!({"unm":"hero","o":{"strFrame":"Vault","strPad":"Left"}}),
        )
        .unwrap();
        assert!(out.is_empty());
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(client.generation, generation);
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Vault%Left%\0"
        );
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%retrieveUserData%42%7%\0");
        assert!(out.is_empty());
        assert_eq!(client.readiness(), Readiness::Connected);
    }

    #[tokio::test]
    async fn reloadmap_supersedes_a_pending_entry_only_for_the_named_map() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Joining);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        let old = map_reply(&client);
        let reload = json!({"sName":"cave","sFileName":"Cave/Fixture.swf"});
        observe(&mut client, &mut game, "reloadmap", &reload).unwrap();
        client.receive(old, &mut game).unwrap();
        assert!(game.world.map_file.is_none());
        assert!(out.is_empty());

        let current = map_reply(&client);
        for name in ["other", "Cave", "cave-42"] {
            let other = json!({"sName":name,"sFileName":"Other.swf"});
            observe(&mut client, &mut game, "reloadmap", &other).unwrap();
        }
        observe(
            &mut client,
            &mut game,
            "uotls",
            &json!({"unm":"hero","o":{"strFrame":"Hall","strPad":"Right"}}),
        )
        .unwrap();
        client.receive(current, &mut game).unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Hall%Right%\0"
        );
        assert_eq!(out.try_recv().unwrap(), b"%xt%zm%retrieveUserData%42%7%\0");
        assert!(out.is_empty());
        assert_eq!(client.readiness(), Readiness::Connected);
    }

    #[tokio::test]
    async fn reloadmap_rejects_an_invalid_replacement_until_the_server_corrects_it() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Ready);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        let old = map_reply(&client);
        let invalid = json!({"sName":"cave","sFileName":"../other.swf"});
        observe(&mut client, &mut game, "reloadmap", &invalid).unwrap();
        client.receive(old, &mut game).unwrap();
        assert!(client.progress().borrow().is_err());
        assert!(client.reloadable_room(&game).is_none());
        assert!(matches!(
            client.call(&mut game, "world.reload", &[]),
            Some(Err(_))
        ));
        assert!(game.world.map_file.is_none());
        assert!(out.is_empty());

        let corrected = json!({"sName":"cave","sFileName":"Cave/Revised.swf"});
        observe(&mut client, &mut game, "reloadmap", &corrected).unwrap();
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Ready);
        assert!(client.progress().borrow().is_ok());
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Vault%Left%\0"
        );
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn reloadmap_resets_the_custom_spawn_when_the_replacement_enters() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Ready);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        client.receive(map_reply(&client), &mut game).unwrap();
        let entry = b"%xt%zm%moveToCell%42%Vault%Left%\0";
        assert_eq!(out.try_recv().unwrap(), entry);
        assert_eq!(
            client.call(
                &mut game,
                "world.setSpawnPoint",
                &[Value::Null, Value::Null]
            ),
            Some(Ok(Value::Undefined))
        );
        let reload = json!({"sName":"cave","sFileName":"Cave/Fixture.swf"});
        observe(&mut client, &mut game, "reloadmap", &reload).unwrap();
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(out.try_recv().unwrap(), entry);

        observe(
            &mut client,
            &mut game,
            "resTimed",
            &json!(["resTimed", "42"]),
        )
        .unwrap();
        client
            .receive(Input(client.generation, Reply::Tick), &mut game)
            .unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Enter%Spawn%\0"
        );
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn reloadmap_and_script_reloads_fetch_the_latest_file_and_reenter_once() {
        use tokio::{
            io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
            net::{TcpListener, TcpStream},
        };

        async fn request(server: &TcpListener) -> (String, TcpStream) {
            tokio::time::timeout(Duration::from_secs(2), async {
                let mut stream = BufReader::new(server.accept().await.unwrap().0);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                }
                (path, stream.into_inner())
            })
            .await
            .expect("map request queued behind an older download")
        }

        async fn cancelled(mut socket: TcpStream) {
            let mut bytes = [0];
            let read = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut bytes))
                .await
                .expect("superseded download kept the connection open");
            assert!(matches!(read, Ok(0) | Err(_)));
        }

        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let network = PlayerNetwork::offline(server.local_addr().unwrap());
        let mut client = Client::new(network.open(tokio::runtime::Handle::current()).unwrap());
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Ready);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        let (first, _original) = request(&server).await;
        assert_eq!(first, "/game/gamefiles/maps/cave/fixture.swf");
        client.receive(map_reply(&client), &mut game).unwrap();
        let entry = b"%xt%zm%moveToCell%42%Vault%Left%\0";
        assert_eq!(out.try_recv().unwrap(), entry);
        assert_eq!(client.readiness(), Readiness::Ready);
        let original = client.map_revision().unwrap();

        let mut progress = client.progress();
        game.world.target = Some(mira_protocol::MonMapId(1));
        let unrelated = json!({"sName":"other","sFileName":"Other.swf"});
        observe(&mut client, &mut game, "reloadmap", &unrelated).unwrap();
        assert!(!progress.has_changed().unwrap());
        assert_eq!(client.map_revision(), Some(original));
        assert!(game.world.map_file.is_some());
        assert!(game.world.target.is_some());
        let reload = json!({"sName":"cave","sFileName":"Cave/Revised.swf"});
        observe(&mut client, &mut game, "reloadmap", &reload).unwrap();
        assert!(progress.has_changed().unwrap());
        assert!(game.world.map_file.is_none());
        assert!(game.world.target.is_none());
        assert_eq!(client.readiness(), Readiness::Connected);
        assert_eq!(game.world.location(), Some(("cave", "Vault", "Left")));
        let (revised, stalled) = request(&server).await;
        let path = "/game/gamefiles/maps/cave/revised.swf?";
        assert!(revised.strip_prefix(path).unwrap().parse::<f64>().is_ok());

        let stale = map_reply(&client);
        let timeout = Input(
            client.generation,
            Reply::Map(client.map_request, Err(maps::LoadError::Timeout)),
        );
        client.receive(timeout, &mut game).unwrap();
        cancelled(stalled).await;
        let (mut last, mut retry) = request(&server).await;
        assert!(last.starts_with(path));
        assert_ne!(last, revised);
        retry
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\npartial")
            .await
            .unwrap();
        tokio::task::yield_now().await;
        assert_eq!(
            client.call(&mut game, "world.reload", &[]),
            Some(Ok(Value::Undefined))
        );
        cancelled(retry).await;
        let (replaced, _fresh) = request(&server).await;
        assert!(replaced.starts_with(path));
        assert_ne!(replaced, last);
        last = replaced;
        client.receive(stale, &mut game).unwrap();
        assert_eq!(client.map_revision(), None);
        assert!(out.is_empty());
        progress.borrow_and_update();
        client.receive(map_reply(&client), &mut game).unwrap();
        assert!(progress.has_changed().unwrap());
        assert_eq!(out.try_recv().unwrap(), entry);
        assert_eq!(client.readiness(), Readiness::Ready);
        assert_ne!(client.map_revision().unwrap(), original);

        for (callback, args, expected) in [
            ("world.reload", vec![], Value::Undefined),
            (
                "flash.callGameFunction0",
                vec![Value::from("world.reloadCurrentMap")],
                Value::Null,
            ),
        ] {
            assert_eq!(client.call(&mut game, callback, &args), Some(Ok(expected)));
            assert_eq!(
                client.call(&mut game, "skua.mapLoaded", &[]),
                Some(Ok(Value::Bool(false)))
            );
            let (url, _pending) = request(&server).await;
            assert!(url.starts_with(path));
            assert_ne!(url, last);
            last = url;
            client.receive(map_reply(&client), &mut game).unwrap();
            assert_eq!(out.try_recv().unwrap(), entry);
            assert!(out.is_empty());
            assert_eq!(client.readiness(), Readiness::Ready);
        }
    }

    #[tokio::test]
    async fn forced_moves_are_acknowledged_once_after_a_map_recovers() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Ready);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        client
            .map_failed(BridgeError::Native("offline".into()))
            .unwrap();
        observe(
            &mut client,
            &mut game,
            "gtc",
            &json!(["gtc", "42", "Enter", "Spawn"]),
        )
        .unwrap();
        assert_eq!(game.world.location(), Some(("cave", "Enter", "Spawn")));
        assert!(out.is_empty());
        client.reload_map(&mut game).unwrap();
        observe(
            &mut client,
            &mut game,
            "resTimed",
            &json!(["resTimed", "42", "Vault", "Left"]),
        )
        .unwrap();
        client
            .receive(Input(client.generation, Reply::Tick), &mut game)
            .unwrap();
        assert!(out.is_empty());
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%42%Vault%Left%\0"
        );
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn an_unreadable_first_map_cannot_start_character_loading() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Joining);
        let mut incomplete = room(42);
        incomplete["strMapFileName"] = Json::Null;
        assert!(observe(&mut client, &mut game, "moveToArea", &incomplete).is_err());
        observe(&mut client, &mut game, "moveToArea", &room(43)).unwrap();
        let failed = Input(
            client.generation,
            Reply::Map(client.map_request, Err(maps::LoadError::Invalid)),
        );
        let error = client.receive(failed, &mut game).unwrap_err();
        assert!(client.reloadable_room(&game).is_none());
        assert_eq!(
            client.call(&mut game, "world.reload", &[]),
            Some(Err(BridgeError::NotReady("world.reload")))
        );
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Connected);
        assert!(game.world.map_file.is_none());
        assert!(out.is_empty());
        client.fail(error);
        assert_eq!(client.readiness(), Readiness::Offline);
        assert!(client.progress().borrow().is_err());
    }

    #[tokio::test]
    async fn a_failed_transfer_wakes_waiters_and_a_later_room_can_recover() {
        let mut client = offline_client();
        let out = client.io.open();
        let mut game = GameState::default();
        game.world.identify(EntityId(7), "Hero");
        client.phase(Phase::Ready);
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        let mut progress = client.progress();
        let failed = |client: &Client| {
            Input(
                client.generation,
                Reply::Map(client.map_request, Err(maps::LoadError::Http(503))),
            )
        };
        let stale = map_reply(&client);
        client.receive(failed(&client), &mut game).unwrap();
        client.receive(stale, &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Connected);
        assert!(client.reloadable_room(&game).is_some());
        assert!(!progress.has_changed().unwrap());
        client.receive(failed(&client), &mut game).unwrap();
        client.receive(map_reply(&client), &mut game).unwrap();
        assert!(progress.has_changed().unwrap());
        let error = progress.borrow_and_update().clone().unwrap_err();
        assert!(error.to_string().contains("503"));
        assert_eq!(
            client.call(&mut game, "auth.isLoggedIn", &[]),
            Some(Ok(Value::Bool(true)))
        );
        assert_eq!(
            client.call(&mut game, "world.isLoaded", &[]),
            Some(Ok(Value::Bool(false)))
        );
        assert_eq!(
            client.call(&mut game, "player.getReadiness", &[]),
            Some(Err(error.clone()))
        );
        assert_eq!(
            client.call(&mut game, "world.getJumpChoices", &[Value::Bool(true)]),
            Some(Err(error))
        );
        assert!(game.world.map_file.is_none());
        assert!(out.is_empty());
        assert_eq!(
            client.reloadable_room(&game),
            Some((client.generation, AreaId(42)))
        );
        let late = map_reply(&client);
        assert_eq!(
            client.call(&mut game, "world.reload", &[]),
            Some(Ok(Value::Undefined))
        );
        assert!(client.reloadable_room(&game).is_some());
        assert!(progress.borrow().is_ok());
        client.receive(late, &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Connected);
        let retry = map_reply(&client);
        observe(&mut client, &mut game, "moveToArea", &room(43)).unwrap();
        client.receive(retry, &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Connected);
        assert!(game.world.map_file.is_none());
        assert!(out.is_empty());
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%43%Vault%Left%\0"
        );
        assert!(out.is_empty());
        assert_eq!(client.readiness(), Readiness::Ready);
        assert!(progress.borrow().is_ok());
    }

    #[tokio::test]
    async fn late_http_and_socket_replies_cannot_change_the_current_room_or_character() {
        let mut client = offline_client();
        let mut game = GameState::default();
        let generation = client.generation;
        client.retire();
        for reply in [Reply::Bank(Ok(vec![])), Reply::Socket(SocketEvent::Closed)] {
            client.receive(Input(generation, reply), &mut game).unwrap();
        }
        assert!(!game.inventory.bank_loaded());

        let out = client.io.open();
        client.phase(Phase::Ready);
        game.world.identify(EntityId(7), "hero");
        let chat = json!(["server", "-1", "You joined \"cave-1\"!"]);
        observe(&mut client, &mut game, "server", &chat).unwrap();
        observe(&mut client, &mut game, "moveToArea", &room(42)).unwrap();
        let previous = map_reply(&client);
        observe(&mut client, &mut game, "moveToArea", &room(43)).unwrap();
        for line in [&chat, &chat, &json!(["server", "-1", "Entraste en cave-2"])] {
            observe(&mut client, &mut game, "server", line).unwrap();
        }
        let me = |game: &GameState| game.world.position(game.world.me().unwrap());
        client.receive(previous, &mut game).unwrap();
        assert_eq!(client.readiness(), Readiness::Connected);
        assert!(out.is_empty());
        assert_eq!(me(&game), None);
        client.receive(map_reply(&client), &mut game).unwrap();
        observe(&mut client, &mut game, "server", &chat).unwrap();
        client.receive(map_reply(&client), &mut game).unwrap();
        assert_eq!(
            out.try_recv().unwrap(),
            b"%xt%zm%moveToCell%43%Vault%Left%\0"
        );
        assert!(out.is_empty());
        assert_eq!(client.readiness(), Readiness::Ready);
        assert_eq!(me(&game), Some((127, 303)));
        game.world.walk(345, 280);
        assert_eq!(me(&game), Some((345, 280)));
        observe(&mut client, &mut game, "moveToArea", &room(44)).unwrap();
        assert_eq!(me(&game), None);
    }
}
