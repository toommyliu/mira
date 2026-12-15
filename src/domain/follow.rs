use std::time::Duration;

use serde::Serialize;
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::{
    auth::{self, Logins, SwitchError},
    events::{GameEvent, Kind, KnownPlayer},
    player::{self, Arrival, Refusal},
    players,
    rooms::Rooms,
    world,
};
use crate::{
    bridge::{self, CallError, Event, Lagged, Loader, Subscription},
    roster::{Place, Viewer},
};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
const WATCHED: [Kind; 3] = [Kind::CellChanged, Kind::PlayerLeft, Kind::MapJoined];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Sighting {
    Tab(Place),
    Room { cell: String, pad: String },
    Unseen,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Here {
    pub(crate) server: String,
    pub(crate) map: String,
    pub(crate) room: Option<u32>,
    pub(crate) cell: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Stay,
    Jump { cell: String, pad: String },
    Join(Place),
    Switch { server: String },
    Goto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Lost {
    NotFound,
    LockedZone,
    RoomFull,
    IgnoringGoto,
    Server { server: String, message: String },
    Room,
    Cell,
}

pub(crate) fn sight(
    loader: &impl Loader,
    roster: &Viewer,
    username: &str,
) -> Result<Sighting, CallError> {
    if let Some(place) = tab(roster, username) {
        return Ok(Sighting::Tab(place));
    }
    Ok(match players::get(loader, username)? {
        Some(player) => Sighting::Room {
            cell: player.cell,
            pad: player.pad,
        },
        None => Sighting::Unseen,
    })
}

fn tab(roster: &Viewer, username: &str) -> Option<Place> {
    roster
        .get(username)
        .filter(|listed| !listed.own)
        .and_then(|listed| listed.status.place)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn toward(cell: &str, pad: &str, here: &Here) -> Step {
    if cell.is_empty() || same(cell, &here.cell) {
        Step::Stay
    } else {
        Step::Jump {
            cell: cell.to_owned(),
            pad: pad.to_owned(),
        }
    }
}

pub(crate) fn step(sighting: &Sighting, here: &Here) -> Step {
    match sighting {
        Sighting::Unseen => Step::Goto,
        Sighting::Room { cell, pad } => toward(cell, pad, here),
        Sighting::Tab(there) if !same(&there.server, &here.server) => Step::Switch {
            server: there.server.clone(),
        },
        Sighting::Tab(there)
            if there.room.is_some() && there.room == here.room && same(&there.map, &here.map) =>
        {
            toward(&there.cell, &there.pad, here)
        }
        Sighting::Tab(there) if there.room.is_none() || same(&there.map, world::HOUSE) => {
            Step::Goto
        }
        Sighting::Tab(there) => Step::Join(there.clone()),
    }
}

pub(crate) async fn reach(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    username: &str,
    step: Step,
) -> Result<Option<Lost>, CallError> {
    Ok(match step {
        Step::Stay => None,
        Step::Jump { cell, pad } => {
            let pad = (!pad.is_empty()).then_some(pad.as_str());
            let jumped =
                player::respawned(loader).await? && player::jump(loader, &cell, pad, true).await?;
            (!jumped).then_some(Lost::Cell)
        }
        Step::Join(place) => {
            let joined = player::join(
                loader,
                subscribe,
                &place.area(),
                Rooms::Public,
                Some(&place.cell),
                Some(&place.pad),
            )
            .await?
                && world::room_number(loader)? == place.room;
            (!joined).then_some(Lost::Room)
        }
        Step::Switch { .. } | Step::Goto => match player::go_to(loader, subscribe, username).await?
        {
            Arrival::Arrived => None,
            Arrival::Refused(Refusal::LockedZone) => Some(Lost::LockedZone),
            Arrival::Refused(Refusal::RoomFull) => Some(Lost::RoomFull),
            Arrival::Refused(Refusal::IgnoringGoto) => Some(Lost::IgnoringGoto),
            Arrival::Missed => Some(Lost::NotFound),
        },
    })
}

enum Attempt {
    Idle,
    Stayed,
    Moved,
    Failed(Lost),
}

enum Heard {
    Nothing,
    Me,
    Leader,
}

struct Failure {
    lost: Lost,
    retry_at: Instant,
}

pub(crate) struct Follow {
    leader: String,
    me: String,
    events: Subscription,
    leader_seen: u64,
    own_seen: u64,
    due: bool,
    retry: Duration,
    failed: Option<Failure>,
    reported: Option<Lost>,
    switching: Option<String>,
}

impl Follow {
    pub(crate) fn new(
        leader: &str,
        me: &str,
        subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription,
    ) -> Self {
        Self {
            leader: leader.to_owned(),
            me: me.to_owned(),
            events: subscribe(|event| WATCHED.iter().any(|kind| kind.wants(event))),
            leader_seen: 0,
            own_seen: 0,
            due: true,
            retry: FIRST_RETRY,
            failed: None,
            reported: None,
            switching: None,
        }
    }

    pub(crate) async fn next(
        &mut self,
        loader: &impl Loader,
        subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
        roster: &Viewer,
        logins: &Logins,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Option<Lost>, CallError> {
        loop {
            if *stop.borrow_and_update() {
                return Ok(None);
            }
            if std::mem::take(&mut self.due) {
                let lost = match self.act(loader, subscribe, roster, logins, stop).await {
                    Err(CallError::Threw { .. })
                        if self.switching.is_none() && !bridge::auth::is_logged_in(loader)? =>
                    {
                        None
                    }
                    acted => acted?,
                };
                if let Some(lost) = lost
                    && !*stop.borrow()
                    && self.reported.as_ref() != Some(&lost)
                {
                    self.reported = Some(lost.clone());
                    return Ok(Some(lost));
                }
                continue;
            }
            let retry_at = self.failed.as_ref().map(|failed| failed.retry_at);
            let retry = async {
                match retry_at {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() {
                        return Ok(None);
                    }
                }
                _ = roster.changed(&self.leader, Some(self.leader_seen)) => self.due = true,
                _ = roster.changed(&self.me, Some(self.own_seen)) => self.due = true,
                event = self.events.next() => {
                    self.due = !matches!(self.heard(event), Heard::Nothing);
                }
                () = retry => self.due = true,
            }
        }
    }

    async fn act(
        &mut self,
        loader: &impl Loader,
        subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
        roster: &Viewer,
        logins: &Logins,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Option<Lost>, CallError> {
        let attempt = self
            .attempt(loader, subscribe, roster, logins, stop)
            .await?;
        self.settle(loader, attempt).await
    }

    async fn attempt(
        &mut self,
        loader: &impl Loader,
        subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
        roster: &Viewer,
        logins: &Logins,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Attempt, CallError> {
        self.leader_seen = roster.version(&self.leader);
        self.own_seen = roster.version(&self.me);
        let own = match roster.get(&self.me).and_then(|listed| listed.status.place) {
            Some(own) if bridge::auth::is_logged_in(loader)? => own,
            _ => {
                let Some(server) = self.switching.clone() else {
                    return Ok(Attempt::Idle);
                };
                let server = tab(roster, &self.leader).map_or(server, |there| there.server);
                return self.switch(loader, logins, &server, stop).await;
            }
        };
        self.switching = None;
        let sighting = sight(loader, roster, &self.leader)?;
        let here = Here {
            server: own.server,
            map: own.map,
            room: own.room,
            cell: bridge::player::get_cell(loader)?.unwrap_or_default(),
        };
        match step(&sighting, &here) {
            Step::Stay => Ok(Attempt::Stayed),
            Step::Switch { server } => self.switch(loader, logins, &server, stop).await,
            step => Ok(match reach(loader, subscribe, &self.leader, step).await? {
                None => Attempt::Moved,
                Some(_) if !auth::in_game(loader)? => Attempt::Idle,
                Some(lost) => Attempt::Failed(lost),
            }),
        }
    }

    async fn switch(
        &mut self,
        loader: &impl Loader,
        logins: &Logins,
        server: &str,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Attempt, CallError> {
        if matches!(
            &self.failed,
            Some(Failure { lost: Lost::Server { server: refused, .. }, retry_at })
                if same(refused, server) && Instant::now() < *retry_at
        ) {
            return Ok(Attempt::Idle);
        }
        let _moving = loader.moves().begin();
        self.switching = Some(server.to_owned());
        match logins.switch(loader, server, stop).await {
            Ok(switched) => {
                self.switching = None;
                Ok(if switched {
                    Attempt::Moved
                } else {
                    Attempt::Stayed
                })
            }
            Err(SwitchError::Call(error)) => Err(error),
            Err(error) => Ok(Attempt::Failed(Lost::Server {
                server: server.to_owned(),
                message: error.to_string(),
            })),
        }
    }

    async fn settle(
        &mut self,
        loader: &impl Loader,
        attempt: Attempt,
    ) -> Result<Option<Lost>, CallError> {
        let failed = self.failed.take();
        let lost = match attempt {
            Attempt::Idle => {
                self.failed = failed.filter(|failed| Instant::now() < failed.retry_at);
                return Ok(None);
            }
            Attempt::Stayed => None,
            Attempt::Moved => {
                world::set_spawn_point(loader, None, None).await?;
                None
            }
            Attempt::Failed(lost) => Some(lost),
        };
        if let Some(drained) = self.events.try_drain() {
            self.due = drained.lagged
                || drained
                    .events
                    .into_iter()
                    .any(|event| matches!(self.heard(Ok(event)), Heard::Leader));
        }
        match &lost {
            Some(lost) => {
                self.failed = Some(Failure {
                    lost: lost.clone(),
                    retry_at: Instant::now() + self.retry,
                });
                self.retry = (self.retry * 2).min(LAST_RETRY);
            }
            None => self.retry = FIRST_RETRY,
        }
        Ok(lost)
    }

    fn heard(&self, event: Result<Event, Lagged>) -> Heard {
        let Ok(event) = event else {
            return Heard::Leader;
        };
        let mut read = Vec::new();
        let me = KnownPlayer {
            username: Some(&self.me),
            user_id: None,
        };
        for kind in WATCHED {
            kind.read(&event, &me, &mut read);
        }
        let mut heard = Heard::Nothing;
        for event in read {
            match event {
                GameEvent::CellChanged { username, .. }
                | GameEvent::PlayerLeft { username, .. }
                    if same(&username, &self.leader) =>
                {
                    return Heard::Leader;
                }
                GameEvent::CellChanged { is_self: true, .. } | GameEvent::MapJoined { .. } => {
                    heard = Heard::Me;
                }
                _ => {}
            }
        }
        heard
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;
    use tokio::{
        task::{JoinHandle, LocalSet, spawn_local},
        time::{sleep, timeout},
    };

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness},
        roster::{Roster, Seat, Status},
    };

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Spot {
        server: &'static str,
        map: &'static str,
        room: u32,
        cell: &'static str,
    }

    fn at(map: &'static str, room: u32, cell: &'static str) -> Spot {
        Spot {
            server: "Twilly",
            map,
            room,
            cell,
        }
    }

    impl Spot {
        fn room_of(&self, other: &Spot) -> bool {
            (self.server, self.map, self.room) == (other.server, other.map, other.room)
        }

        fn place(&self) -> Place {
            Place {
                server: self.server.into(),
                map: self.map.into(),
                room: Some(self.room),
                house: None,
                cell: self.cell.into(),
                pad: "Left".into(),
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Answer {
        Move,
        Refuse(&'static str),
        Silent,
    }

    struct World {
        me: Spot,
        leader: Spot,
        online: bool,
        selection: Option<Instant>,
        login_takes: Duration,
        login_throws: bool,
        idle_checks: Option<usize>,
        answer: Answer,
        connect: Option<&'static str>,
        moves: Vec<String>,
        spawns: usize,
        lag: bool,
        dead: bool,
        fighting: bool,
    }

    struct Scene {
        world: Rc<RefCell<World>>,
        loader: Rc<FakeLoader>,
        events: Rc<Events>,
        roster: Roster,
        mine: Rc<RefCell<Seat>>,
        tab: RefCell<Option<Seat>>,
        logins: Rc<Logins>,
    }

    fn packet(data: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: data.to_string().into(),
        }
    }

    fn moved_to(map: &str) -> Event {
        packet(json!({ "type": "json", "dataObj": { "cmd": "moveToArea", "strMapName": map } }))
    }

    fn update(username: &str, cell: &str, joined: bool) -> Event {
        let mut changes = json!({ "strFrame": cell, "strPad": "Left" });
        if joined {
            changes["strUsername"] = json!(username);
        }
        packet(
            json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": username, "o": changes } }),
        )
    }

    fn warning(message: &str) -> Event {
        packet(json!({ "type": "str", "dataObj": ["warning", "-1", message] }))
    }

    fn own_status(world: &World) -> Status {
        Status {
            username: "Follower".into(),
            place: world.online.then(|| world.me.place()),
            script: None,
        }
    }

    fn text(value: &Value) -> String {
        match value {
            Value::String(text) => text.clone(),
            other => panic!("expected text, got {other:?}"),
        }
    }

    fn quoted(text: &str) -> Value {
        Value::String(serde_json::to_string(text).unwrap())
    }

    fn scene(me: Spot, leader: Spot) -> Scene {
        let world = Rc::new(RefCell::new(World {
            me,
            leader,
            online: true,
            selection: None,
            login_takes: Duration::ZERO,
            login_throws: false,
            idle_checks: None,
            answer: Answer::Move,
            connect: None,
            moves: Vec::new(),
            spawns: 0,
            lag: false,
            dead: false,
            fighting: false,
        }));
        let events = Rc::new(Events::default());
        let roster = Roster::default();
        let mine = Rc::new(RefCell::new(roster.seat()));
        mine.borrow_mut().publish(Some(own_status(&world.borrow())));
        let loader = FakeLoader::new({
            let (world, events, mine) = (world.clone(), events.clone(), mine.clone());
            move |callback, args| {
                let mut world = world.borrow_mut();
                let world = &mut *world;
                let mut moved = None;
                let listed = world.selection.is_some_and(|at| Instant::now() >= at);
                if !world.online
                    && matches!(
                        callback,
                        "player.getCell" | "players.get" | "player.getHp" | "player.getState"
                    )
                {
                    return Err(CallError::Threw {
                        callback,
                        message: "world is null".into(),
                    });
                }
                if let ("auth.isLoggedIn", false, Some(left)) =
                    (callback, world.online, &mut world.idle_checks)
                {
                    assert!(*left > 0, "the follow keeps checking a logged-out tab");
                    *left -= 1;
                }
                let reply = match callback {
                    "auth.isLoggedIn" | "player.hasAvatar" => Value::Bool(world.online),
                    "player.getReadiness" => readiness(world.online, world.online, world.online),
                    "player.getHp" => Value::Number(if world.dead { 0.0 } else { 100.0 }),
                    "player.getState" => Value::Number(match (world.dead, world.fighting) {
                        (true, _) => 0.0,
                        (false, true) => 2.0,
                        (false, false) => 1.0,
                    }),
                    "player.getCell" => Value::String(world.me.cell.into()),
                    "player.getMap" => Value::String(world.me.map.into()),
                    "flash.getGameObject" if args == ["world.strAreaName".into()] => {
                        quoted(&format!("{}-{}", world.me.map, world.me.room))
                    }
                    "flash.getGameObject" if args == ["objServerInfo.sName".into()] => {
                        quoted(world.me.server)
                    }
                    "flash.getGameObjectS" if args == ["loginInfo.strUsername".into()] => {
                        quoted("Follower")
                    }
                    "flash.getGameObjectS" => quoted("secret"),
                    "flash.isNull" if args == ["mcLogin.sl.iList".into()] => Value::Bool(!listed),
                    "flash.isNull" => Value::Bool(false),
                    "flash.getConnMcText" | "auth.getServers" => Value::Null,
                    "world.getCells" => Value::List(
                        ["Enter", "r2", "r3", "Boss"]
                            .map(|cell| Value::String(cell.into()))
                            .to_vec(),
                    ),
                    "world.isCellReady" => Value::Bool(
                        world.online && world.me.cell.eq_ignore_ascii_case(&text(&args[0])),
                    ),
                    "world.isActionAvailable" => Value::Bool(true),
                    "world.setSpawnPoint" => {
                        world.spawns += 1;
                        Value::Null
                    }
                    "players.get" => {
                        if world.me.room_of(&world.leader) {
                            Value::Object(
                                [
                                    ("username", Value::String("leader".into())),
                                    ("userId", Value::Number(2.0)),
                                    ("cell", Value::String(world.leader.cell.into())),
                                    ("pad", Value::String("Left".into())),
                                ]
                                .into_iter()
                                .map(|(key, value)| (key.to_owned(), value))
                                .collect(),
                            )
                        } else {
                            Value::Null
                        }
                    }
                    "player.jump" if world.dead => Value::Null,
                    "player.jump" => {
                        let cell = text(&args[0]);
                        world.moves.push(format!("jump {cell}"));
                        world.me.cell = ["Enter", "r2", "r3", "Boss"]
                            .into_iter()
                            .find(|known| known.eq_ignore_ascii_case(&cell))
                            .unwrap();
                        moved = Some(update("Follower", world.me.cell, false));
                        Value::Null
                    }
                    "player.joinMap" => {
                        let area = text(&args[0]);
                        world.moves.push(format!("join {area}"));
                        let (map, room) = area.split_once('-').unwrap();
                        world.me = Spot {
                            map: ["battleon", "yulgar"]
                                .into_iter()
                                .find(|known| *known == map)
                                .unwrap(),
                            room: room.parse().unwrap(),
                            cell: "Enter",
                            ..world.me
                        };
                        moved = Some(moved_to(world.me.map));
                        Value::Null
                    }
                    "player.goToPlayer" => {
                        world.moves.push("goto".into());
                        match world.answer {
                            Answer::Move if world.leader.server == world.me.server => {
                                world.me = world.leader;
                                moved = Some(moved_to(world.me.map));
                            }
                            Answer::Move => {
                                moved = Some(warning("Player 'leader' could not be found."));
                            }
                            Answer::Refuse(message) => moved = Some(warning(message)),
                            Answer::Silent => {}
                        }
                        Value::Null
                    }
                    "auth.logout" => {
                        world.moves.push("logout".into());
                        world.online = false;
                        events.publish(&Event::Connection {
                            status: "OnConnectionLost".into(),
                        });
                        Value::Null
                    }
                    "auth.isTemporarilyKicked" => Value::Bool(false),
                    "auth.login" if world.login_throws => {
                        return Err(CallError::Threw {
                            callback,
                            message: "login is not a function".into(),
                        });
                    }
                    "auth.login" => {
                        world.moves.push("login".into());
                        world.selection = Some(Instant::now() + world.login_takes);
                        Value::Null
                    }
                    "auth.connectTo" if !listed => Value::Null,
                    "auth.connectTo" => {
                        let server = text(&args[0]);
                        world.moves.push(format!("connect {server}"));
                        let status = match world.connect {
                            Some(message) => {
                                json!({ "status": "refused", "reason": "full", "message": message })
                            }
                            None => {
                                world.selection = None;
                                world.online = true;
                                world.me = Spot {
                                    server: ["Twilly", "Yorumi"]
                                        .into_iter()
                                        .find(|known| *known == server)
                                        .unwrap(),
                                    ..at("battleon", 1, "Enter")
                                };
                                moved = Some(moved_to("battleon"));
                                events.publish(&Event::Connection {
                                    status: "OnConnection".into(),
                                });
                                json!({ "status": "selected" })
                            }
                        };
                        crate::bridge::from_json(status)
                    }
                    other => panic!("unexpected call {other} {args:?}"),
                };
                if let Some(event) = moved {
                    events.publish(&event);
                    if !world.lag {
                        mine.borrow_mut().publish(Some(own_status(world)));
                    }
                }
                if callback == "auth.logout" && !world.lag {
                    mine.borrow_mut().publish(Some(own_status(world)));
                }
                Ok(reply)
            }
        });
        Scene {
            world,
            loader: Rc::new(loader),
            events,
            roster,
            mine,
            tab: RefCell::new(None),
            logins: Rc::new(Logins::default()),
        }
    }

    struct Following {
        lost: Rc<RefCell<Vec<Lost>>>,
        stop: watch::Sender<bool>,
        done: JoinHandle<()>,
    }

    impl Scene {
        fn moves(&self) -> Vec<String> {
            std::mem::take(&mut self.world.borrow_mut().moves)
        }

        fn open_leader_tab(&self) {
            let mut seat = self.roster.seat();
            seat.publish(Some(self.leader_status()));
            *self.tab.borrow_mut() = Some(seat);
        }

        fn leader_status(&self) -> Status {
            Status {
                username: "Leader".into(),
                place: Some(self.world.borrow().leader.place()),
                script: None,
            }
        }

        fn leader_to(&self, to: Spot) {
            let (from, me) = {
                let mut world = self.world.borrow_mut();
                let from = std::mem::replace(&mut world.leader, to);
                (from, world.me)
            };
            let event = match (from.room_of(&me), to.room_of(&me)) {
                (true, true) => Some(update("Leader", to.cell, false)),
                (true, false) => Some(packet(
                    json!({ "type": "str", "dataObj": ["exitArea", "-1", "2", "Leader"] }),
                )),
                (false, true) => Some(update("Leader", to.cell, true)),
                (false, false) => None,
            };
            if let Some(event) = event {
                self.events.publish(&event);
            }
            if let Some(seat) = self.tab.borrow_mut().as_mut() {
                seat.publish(Some(self.leader_status()));
            }
        }

        fn me_to(&self, cell: &'static str) {
            self.world.borrow_mut().me.cell = cell;
            self.events.publish(&update("Follower", cell, false));
            self.publish_me();
        }

        fn publish_me(&self) {
            self.mine
                .borrow_mut()
                .publish(Some(own_status(&self.world.borrow())));
        }

        fn follow(&self) -> Following {
            let lost = Rc::new(RefCell::new(Vec::new()));
            let (stop, mut stopped) = watch::channel(false);
            let (loader, events, logins) = (
                self.loader.clone(),
                self.events.clone(),
                self.logins.clone(),
            );
            let roster = self.mine.borrow().viewer();
            let seen = lost.clone();
            let done = spawn_local(async move {
                let subscribe = |wants| events.subscribe(wants);
                let mut follow = Follow::new("Leader", "Follower", subscribe);
                while let Some(lost) = follow
                    .next(&loader, &subscribe, &roster, &logins, &mut stopped)
                    .await
                    .unwrap()
                {
                    seen.borrow_mut().push(lost);
                }
            });
            Following { lost, stop, done }
        }
    }

    async fn settle() {
        sleep(Duration::from_millis(500)).await;
    }

    fn place(server: &str, map: &str, room: Option<u32>, cell: &str) -> Place {
        Place {
            server: server.into(),
            map: map.into(),
            room,
            house: None,
            cell: cell.into(),
            pad: "Left".into(),
        }
    }

    fn jump(cell: &str) -> Step {
        Step::Jump {
            cell: cell.into(),
            pad: "Left".into(),
        }
    }

    fn lost(following: &Following) -> Vec<Lost> {
        following.lost.borrow().clone()
    }

    #[tokio::test(start_paused = true)]
    async fn a_leader_outside_mira_is_followed_by_jumps_in_the_room_and_goto_out_of_it() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "Enter"));
                scene.world.borrow_mut().fighting = true;
                let following = scene.follow();
                settle().await;
                assert_eq!(scene.moves(), Vec::<String>::new());

                scene.leader_to(at("battleon", 1, "r2"));
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);
                assert_eq!(scene.loader.count("combat.cancelAutoAttack"), 0);
                assert_eq!(scene.world.borrow().spawns, 1);

                scene.world.borrow_mut().fighting = false;
                scene.world.borrow_mut().answer =
                    Answer::Refuse("Cannot goto to player in a Locked zone.");
                scene.leader_to(at("lockedzone", 3, "Enter"));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);

                scene.leader_to(at("battleon", 1, "r3"));
                settle().await;
                assert_eq!(scene.moves(), ["jump r3"]);

                scene.world.borrow_mut().answer = Answer::Move;
                scene.leader_to(at("yulgar", 5, "Boss"));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(scene.world.borrow().me, at("yulgar", 5, "Boss"));
                assert_eq!(lost(&following), [Lost::LockedZone]);

                scene.world.borrow_mut().answer =
                    Answer::Refuse("Cannot goto to player in a Locked zone.");
                scene.leader_to(at("lockedzone", 3, "Enter"));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(lost(&following), [Lost::LockedZone]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_leader_in_another_tab_is_joined_switched_to_or_reached_by_goto() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "r2"));
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                let following = scene.follow();
                settle().await;
                assert_eq!(scene.moves(), ["join yulgar-5", "jump r2"]);

                scene.leader_to(Spot {
                    server: "Yorumi",
                    ..at("yulgar", 7, "r3")
                });
                sleep(Duration::from_secs(5)).await;
                assert_eq!(
                    scene.moves(),
                    [
                        "logout",
                        "login",
                        "connect Yorumi",
                        "join yulgar-7",
                        "jump r3"
                    ]
                );

                {
                    let mut seat = scene.tab.borrow_mut();
                    scene.world.borrow_mut().leader = Spot {
                        server: "Yorumi",
                        ..at("house", 9, "Enter")
                    };
                    seat.as_mut().unwrap().publish(Some(Status {
                        place: Some(Place {
                            house: Some("Leader".into()),
                            ..scene.world.borrow().leader.place()
                        }),
                        ..scene.leader_status()
                    }));
                }
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(scene.world.borrow().me.map, "house");
                assert!(lost(&following).is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_tab_comes_back_when_moved_off_the_leaders_cell_and_ignores_a_new_pad() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "r2"), at("battleon", 1, "r2"));
                let _following = scene.follow();
                settle().await;

                scene.me_to("r3");
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);

                let calls = scene.loader.total_calls();
                scene.events.publish(&packet(json!({ "type": "json", "dataObj":
                    { "cmd": "uotls", "unm": "Leader", "o": { "strFrame": "r2", "strPad": "Right" } } })));
                settle().await;
                assert_eq!(scene.moves(), Vec::<String>::new());
                assert_eq!(
                    scene.loader.calls()[calls..],
                    ["auth.isLoggedIn", "players.get", "player.getCell"]
                );

                let calls = scene.loader.total_calls();
                scene.events.publish(&update("Stranger", "r3", false));
                settle().await;
                assert_eq!(scene.loader.total_calls(), calls);

                scene.world.borrow_mut().me = at("yulgar", 4, "Enter");
                scene.events.publish(&moved_to("yulgar"));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(scene.world.borrow().me, at("battleon", 1, "r2"));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_wake_reads_the_game_at_most_three_times_before_it_moves() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
                scene.open_leader_tab();
                let _following = scene.follow();
                settle().await;
                assert_eq!(scene.moves(), ["join yulgar-5"]);

                let calls = scene.loader.total_calls();
                scene.leader_to(at("yulgar", 5, "r2"));
                settle().await;
                assert_eq!(
                    scene.loader.calls()[calls..][..3],
                    ["auth.isLoggedIn", "player.getCell", "player.getHp"]
                );
                assert_eq!(scene.moves(), ["jump r2"]);

                scene.tab.borrow_mut().take();
                let calls = scene.loader.total_calls();
                scene.leader_to(at("yulgar", 5, "r3"));
                settle().await;
                assert_eq!(
                    scene.loader.calls()[calls..][..4],
                    [
                        "auth.isLoggedIn",
                        "players.get",
                        "player.getCell",
                        "player.getHp"
                    ]
                );
                assert_eq!(scene.moves(), ["jump r3"]);
                assert_eq!(scene.loader.count("players.get"), 2);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_goto_backs_off_retries_on_a_wake_and_reports_each_reason_once() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("lockedzone", 3, "Enter"));
                scene.world.borrow_mut().answer =
                    Answer::Refuse("Cannot goto to player in a Locked zone.");
                let started = tokio::time::Instant::now();
                let gotos = Rc::new(RefCell::new(Vec::new()));
                let following = scene.follow();
                let watch = {
                    let (scene_world, gotos) = (scene.world.clone(), gotos.clone());
                    spawn_local(async move {
                        let mut seen = 0;
                        loop {
                            sleep(Duration::from_millis(10)).await;
                            let sent = scene_world.borrow().moves.len();
                            if sent > seen {
                                seen = sent;
                                gotos.borrow_mut().push(started.elapsed().as_secs());
                            }
                        }
                    })
                };
                sleep(Duration::from_secs(70)).await;
                assert_eq!(*gotos.borrow(), [0, 1, 3, 7, 15, 31, 61]);

                gotos.borrow_mut().clear();
                scene.leader_to(at("lockedzone", 3, "r2"));
                settle().await;
                assert!(gotos.borrow().is_empty(), "{:?}", gotos.borrow());

                scene.events.publish(&update("Follower", "Enter", false));
                settle().await;
                assert_eq!(*gotos.borrow(), [70]);

                scene.world.borrow_mut().answer =
                    Answer::Refuse("Player2 is ignoring goto requests.");
                scene.events.publish(&update("Follower", "Enter", false));
                settle().await;
                assert_eq!(*gotos.borrow(), [70, 71]);
                watch.abort();
                assert_eq!(scene.moves().len(), 9);
                assert_eq!(lost(&following), [Lost::LockedZone, Lost::IgnoringGoto]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_logged_out_tab_is_left_alone_once_its_retry_has_come_due() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("lockedzone", 3, "Enter"));
                scene.world.borrow_mut().answer =
                    Answer::Refuse("Cannot goto to player in a Locked zone.");
                let following = scene.follow();
                sleep(Duration::from_secs(20)).await;

                {
                    let mut world = scene.world.borrow_mut();
                    world.online = false;
                    world.idle_checks = Some(2);
                }
                sleep(Duration::from_secs(120)).await;
                assert!(!following.done.is_finished());
                assert_eq!(scene.world.borrow().idle_checks, Some(1));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_that_reaches_the_leader_resets_the_backoff() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("lockedzone", 3, "Enter"));
                let locked = Answer::Refuse("Cannot goto to player in a Locked zone.");
                scene.world.borrow_mut().answer = locked;
                let following = scene.follow();
                sleep(Duration::from_secs(20)).await;
                assert_eq!(scene.moves().len(), 5);

                scene.world.borrow_mut().answer = Answer::Move;
                scene.events.publish(&update("Follower", "Enter", false));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(scene.world.borrow().me, at("lockedzone", 3, "Enter"));

                scene.world.borrow_mut().answer = locked;
                scene.leader_to(at("yulgar", 5, "Enter"));
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                sleep(Duration::from_secs(1)).await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(lost(&following), [Lost::LockedZone]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_leader_move_lost_to_an_overflow_during_a_step_is_acted_on_when_it_ends() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
                scene.world.borrow_mut().answer = Answer::Silent;
                let following = scene.follow();
                sleep(Duration::from_secs(1)).await;
                assert_eq!(scene.moves(), ["goto"]);

                scene.leader_to(at("battleon", 1, "r2"));
                for _ in 0..crate::bridge::MAILBOX_CAPACITY {
                    scene.events.publish(&update("Stranger", "r3", false));
                }
                sleep(Duration::from_millis(19_500)).await;
                assert_eq!(scene.moves(), ["jump r2"]);
                assert_eq!(lost(&following), [Lost::NotFound]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_switch_is_a_move_that_fights_stand_down_for() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let calm = scene.loader.moves().calm().await;
                let _following = scene.follow();
                settle().await;
                assert_eq!(scene.moves()[..3], ["logout", "login", "connect Yorumi"]);
                assert!(calm.broken());
                assert!(!scene.loader.moves().moving());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_before_a_login_slot_keeps_the_tab_on_its_server() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        LocalSet::new()
            .run_until(async {
                let mut scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins = Rc::new(Logins::gated(&GATE));
                scene.logins.reserve_slot();
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                let following = scene.follow();
                settle().await;
                assert!(scene.loader.moves().moving());
                following.stop.send_replace(true);
                following.done.await.unwrap();
                assert!(scene.moves().is_empty());
                assert!(scene.world.borrow().online);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_mid_switch_connects_without_following_into_the_next_map() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().login_takes = Duration::from_secs(8);
                let following = scene.follow();
                settle().await;
                assert_eq!(scene.moves(), ["logout", "login"]);
                assert!(!scene.world.borrow().online);

                following.stop.send_replace(true);
                following.done.await.unwrap();
                assert_eq!(scene.moves(), ["connect Yorumi"]);
                assert!(scene.world.borrow().online);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_during_a_move_lets_it_finish_and_takes_no_further_step() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
                scene.world.borrow_mut().answer = Answer::Silent;
                let following = scene.follow();
                sleep(Duration::from_secs(1)).await;
                assert_eq!(scene.moves(), ["goto"]);

                following.stop.send_replace(true);
                scene.events.publish(&update("Leader", "r2", true));
                sleep(Duration::from_secs(10)).await;
                assert!(!following.done.is_finished());

                sleep(Duration::from_secs(10)).await;
                assert!(following.done.is_finished());
                assert_eq!(scene.moves(), Vec::<String>::new());
                assert!(lost(&following).is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_tab_logged_out_mid_move_waits_to_be_back_without_reporting_or_logging_in() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
                scene.logins.connected(&*scene.loader);
                scene.world.borrow_mut().answer = Answer::Silent;
                let following = scene.follow();
                sleep(Duration::from_secs(1)).await;
                scene.world.borrow_mut().online = false;
                scene.publish_me();
                sleep(Duration::from_secs(120)).await;
                assert_eq!(scene.moves(), ["goto"]);
                assert!(lost(&following).is_empty());

                scene.world.borrow_mut().answer = Answer::Move;
                scene.world.borrow_mut().online = true;
                scene.events.publish(&moved_to("battleon"));
                scene.publish_me();
                settle().await;
                assert_eq!(scene.moves(), ["goto"]);
                assert_eq!(scene.world.borrow().me, at("yulgar", 5, "Enter"));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_wake_on_a_disconnected_tab_the_roster_still_places_reads_no_game_state() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "Enter"));
                let following = scene.follow();
                settle().await;

                scene.world.borrow_mut().online = false;
                let calls = scene.loader.total_calls();
                scene.leader_to(at("battleon", 1, "r2"));
                settle().await;
                assert_eq!(scene.loader.calls()[calls..], ["auth.isLoggedIn"]);
                assert!(!following.done.is_finished());

                scene.publish_me();
                scene.world.borrow_mut().online = true;
                scene.publish_me();
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);
                assert!(lost(&following).is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnect_during_a_move_waits_for_the_tab_to_be_back() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "r2"));
                scene.world.borrow_mut().dead = true;
                let following = scene.follow();
                sleep(Duration::from_secs(1)).await;

                scene.world.borrow_mut().online = false;
                scene.publish_me();
                sleep(Duration::from_secs(1)).await;
                assert!(!following.done.is_finished());

                {
                    let mut world = scene.world.borrow_mut();
                    (world.online, world.dead) = (true, false);
                }
                scene.publish_me();
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);
                assert!(lost(&following).is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_game_error_during_a_switch_ends_the_follow() {
        let scene = scene(
            at("battleon", 1, "Enter"),
            Spot {
                server: "Yorumi",
                ..at("yulgar", 5, "Enter")
            },
        );
        scene.logins.connected(&*scene.loader);
        scene.open_leader_tab();
        scene.world.borrow_mut().login_throws = true;
        let subscribe = |wants| scene.events.subscribe(wants);
        let mut follow = Follow::new("Leader", "Follower", subscribe);
        let (_stop, mut stopped) = watch::channel(false);
        let roster = scene.mine.borrow().viewer();
        let ended = timeout(
            Duration::from_secs(60),
            follow.next(
                &*scene.loader,
                &subscribe,
                &roster,
                &scene.logins,
                &mut stopped,
            ),
        )
        .await;
        assert!(
            matches!(
                ended,
                Ok(Err(CallError::Threw {
                    callback: "auth.login",
                    ..
                }))
            ),
            "{ended:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_switch_is_reported_and_finished_later_without_another_logout() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let following = scene.follow();
                settle().await;
                let moves = scene.moves();
                assert_eq!(moves[..3], ["logout", "login", "connect Yorumi"]);
                assert!(
                    moves[3..].iter().all(|step| step == "connect Yorumi"),
                    "{moves:?}"
                );
                assert_eq!(
                    lost(&following),
                    [Lost::Server {
                        server: "Yorumi".into(),
                        message: "Server is full.".into()
                    }]
                );

                scene.world.borrow_mut().connect = None;
                sleep(Duration::from_secs(5)).await;
                assert_eq!(scene.moves(), ["connect Yorumi", "join yulgar-5"]);
                assert_eq!(lost(&following).len(), 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_switch_waits_out_its_backoff_once_the_tab_is_back_on_its_old_server() {
        LocalSet::new()
            .run_until(async {
                let yorumi = Spot {
                    server: "Yorumi",
                    ..at("yulgar", 5, "Enter")
                };
                let scene = scene(at("battleon", 1, "Enter"), yorumi);
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let following = scene.follow();
                sleep(Duration::from_secs(20)).await;
                scene.moves();

                {
                    let mut world = scene.world.borrow_mut();
                    world.online = true;
                    world.selection = None;
                }
                scene.events.publish(&moved_to("battleon"));
                scene.publish_me();
                settle().await;
                scene.leader_to(Spot {
                    cell: "r2",
                    ..yorumi
                });
                settle().await;
                assert_eq!(scene.moves(), Vec::<String>::new());

                sleep(Duration::from_secs(15)).await;
                assert_eq!(scene.moves()[..3], ["logout", "login", "connect Yorumi"]);
                assert_eq!(lost(&following).len(), 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_disconnect_during_a_refused_switchs_backoff_does_not_end_it() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let _following = scene.follow();
                sleep(Duration::from_secs(20)).await;
                scene.moves();

                for online in [true, false, true] {
                    {
                        let mut world = scene.world.borrow_mut();
                        world.online = online;
                        world.selection = None;
                    }
                    scene.publish_me();
                    settle().await;
                }
                assert_eq!(scene.moves(), Vec::<String>::new());

                sleep(Duration::from_secs(15)).await;
                assert_eq!(scene.moves()[..3], ["logout", "login", "connect Yorumi"]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_leader_that_changes_servers_during_a_refused_switch_is_followed_there() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let _following = scene.follow();
                sleep(Duration::from_secs(20)).await;
                scene.moves();

                scene.world.borrow_mut().connect = None;
                scene.leader_to(at("yulgar", 5, "Enter"));
                settle().await;
                assert_eq!(scene.moves(), ["connect Twilly", "join yulgar-5"]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn auto_relogin_leaves_a_switch_alone_and_later_reconnects_to_the_server_it_reached() {
        use crate::automation::auto_relogin::{self, Settings};

        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().login_takes = Duration::from_secs(4);
                let (_settings, settings) = watch::channel(Settings {
                    enabled: true,
                    ..Settings::default()
                });
                let relogin = spawn_local(auto_relogin::run(
                    scene.loader.clone(),
                    scene.logins.clone(),
                    scene
                        .events
                        .subscribe(|event| matches!(event, Event::Connection { .. })),
                    settings,
                    |_| {},
                ));
                let following = scene.follow();
                settle().await;
                scene.moves();

                scene.leader_to(Spot {
                    server: "Yorumi",
                    ..at("yulgar", 7, "r3")
                });
                sleep(Duration::from_secs(90)).await;
                assert_eq!(
                    scene.moves(),
                    [
                        "logout",
                        "login",
                        "connect Yorumi",
                        "join yulgar-7",
                        "jump r3"
                    ]
                );

                scene.world.borrow_mut().online = false;
                scene.events.publish(&Event::Connection {
                    status: "OnConnectionLost".into(),
                });
                scene.publish_me();
                sleep(Duration::from_secs(90)).await;
                assert_eq!(
                    scene.moves(),
                    ["login", "connect Yorumi", "join yulgar-7", "jump r3"]
                );
                assert!(lost(&following).is_empty());
                relogin.abort();
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_tab_with_no_saved_login_is_not_logged_out_to_switch() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.open_leader_tab();
                let following = scene.follow();
                sleep(Duration::from_secs(5)).await;
                assert_eq!(scene.moves(), Vec::<String>::new());
                assert!(matches!(lost(&following)[..], [Lost::Server { .. }]));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_switch_the_roster_has_not_caught_up_with_does_not_log_out_again() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(
                    at("battleon", 1, "Enter"),
                    Spot {
                        server: "Yorumi",
                        ..at("yulgar", 5, "Enter")
                    },
                );
                scene.open_leader_tab();
                {
                    let mut world = scene.world.borrow_mut();
                    world.lag = true;
                    world.me.server = "Yorumi";
                }
                let _following = scene.follow();
                settle().await;
                assert_eq!(scene.moves(), Vec::<String>::new());

                scene.publish_me();
                settle().await;
                assert_eq!(scene.moves(), ["join yulgar-5"]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_lagged_subscription_wakes_the_loop() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "Enter"));
                let _following = scene.follow();
                settle().await;
                for _ in 0..crate::bridge::MAILBOX_CAPACITY {
                    scene.events.publish(&update("Stranger", "r3", false));
                }
                scene.leader_to(at("battleon", 1, "r2"));
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_dead_tab_respawns_before_it_jumps() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "Enter"));
                let following = scene.follow();
                settle().await;
                scene.world.borrow_mut().dead = true;
                scene.leader_to(at("battleon", 1, "r2"));
                sleep(Duration::from_secs(3)).await;
                scene.world.borrow_mut().dead = false;
                settle().await;
                assert_eq!(scene.moves(), ["jump r2"]);
                assert!(lost(&following).is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_while_with_the_leader_ends_at_once() {
        LocalSet::new()
            .run_until(async {
                let scene = scene(at("battleon", 1, "Enter"), at("battleon", 1, "Enter"));
                let following = scene.follow();
                settle().await;
                let calls = scene.loader.total_calls();
                following.stop.send_replace(true);
                tokio::task::yield_now().await;
                assert!(following.done.is_finished());
                assert_eq!(scene.loader.total_calls(), calls);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_switch_left_unfinished_starts_over_once_the_tab_is_back_in_a_map() {
        LocalSet::new()
            .run_until(async {
                let yorumi = Spot {
                    server: "Yorumi",
                    ..at("yulgar", 5, "Enter")
                };
                let scene = scene(at("battleon", 1, "Enter"), yorumi);
                scene.logins.connected(&*scene.loader);
                scene.open_leader_tab();
                scene.world.borrow_mut().connect = Some("Server is full.");
                let _following = scene.follow();
                settle().await;
                scene.moves();

                {
                    let mut world = scene.world.borrow_mut();
                    world.online = true;
                    world.selection = None;
                    world.connect = None;
                }
                scene.leader_to(at("battleon", 1, "Enter"));
                scene.publish_me();
                settle().await;
                assert_eq!(scene.moves(), Vec::<String>::new());

                scene.leader_to(yorumi);
                sleep(Duration::from_secs(5)).await;
                assert_eq!(
                    scene.moves(),
                    ["logout", "login", "connect Yorumi", "join yulgar-5"]
                );
            })
            .await;
    }

    #[test]
    fn each_sighting_picks_the_cheapest_move_that_reaches_the_leader() {
        let here = Here {
            server: "Twilly".into(),
            map: "battleon".into(),
            room: Some(1234),
            cell: "Enter".into(),
        };
        let room = |cell: &str| Sighting::Room {
            cell: cell.into(),
            pad: "Left".into(),
        };
        let tab = |server, map, room, cell| Sighting::Tab(place(server, map, room, cell));
        let house = Place {
            house: Some("Leader".into()),
            ..place("Twilly", "house", Some(77), "Basement")
        };
        let cases = [
            (room("enter"), Step::Stay),
            (room(""), Step::Stay),
            (room("r2"), jump("r2")),
            (Sighting::Unseen, Step::Goto),
            (tab("twilly", "Battleon", Some(1234), "ENTER"), Step::Stay),
            (tab("Twilly", "battleon", Some(1234), "r2"), jump("r2")),
            (
                tab("Twilly", "battleon", Some(5), "r2"),
                Step::Join(place("Twilly", "battleon", Some(5), "r2")),
            ),
            (
                tab("Twilly", "yulgar", Some(1234), "r2"),
                Step::Join(place("Twilly", "yulgar", Some(1234), "r2")),
            ),
            (tab("Twilly", "battleon", None, "r2"), Step::Goto),
            (Sighting::Tab(house.clone()), Step::Goto),
            (
                tab("Yorumi", "battleon", Some(1234), "Enter"),
                Step::Switch {
                    server: "Yorumi".into(),
                },
            ),
            (
                Sighting::Tab(Place {
                    server: "Yorumi".into(),
                    ..house.clone()
                }),
                Step::Switch {
                    server: "Yorumi".into(),
                },
            ),
        ];
        for (sighting, expected) in cases {
            assert_eq!(step(&sighting, &here), expected, "{sighting:?}");
        }

        let in_house = Here {
            map: "house".into(),
            room: Some(77),
            ..here
        };
        assert_eq!(
            step(&Sighting::Tab(house.clone()), &in_house),
            jump("Basement")
        );
        assert_eq!(
            step(
                &Sighting::Tab(house),
                &Here {
                    cell: "basement".into(),
                    ..in_house
                }
            ),
            Step::Stay
        );
    }
}
