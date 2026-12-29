mod auth;
mod bank;
mod client;
mod combat;
mod inventory;
mod items;
mod player;
mod pump;
mod quests;
mod runtime;
mod settings;
mod shops;
mod skua;
mod world;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, OnceLock},
    task::{Context, Poll, Waker},
};

use futures::future::AbortHandle;
use mira_protocol::{
    Clock, SystemClock, World,
    auth::{DEFAULT_BASE_URL, VersionCache},
    map_cache::MapCache,
    session::{ActionError, SessionHandle},
};
use reqwest::{Client, Url};

use crate::{
    bridge::{BridgeError, Event, Value, WeakBridge},
    domain::auth::Credentials,
    net::PlayerNetwork,
    session::Executor,
};
use auth::Login;
use pump::Connection;
#[cfg(test)]
pub(crate) use runtime::Msg;

type Result<T> = std::result::Result<T, BridgeError>;

pub(crate) struct Runtime {
    inbox: std::sync::mpsc::Sender<runtime::Msg>,
    pub(crate) exit: crate::session::PlayerExit,
    running: Option<tokio::sync::watch::Sender<()>>,
}

pub(crate) struct Resources {
    network: Arc<PlayerNetwork>,
    base_url: Url,
    clock: Arc<dyn Clock>,
    maps: OnceLock<MapCache>,
    version: VersionCache,
}

impl Resources {
    pub(crate) fn new(network: Arc<PlayerNetwork>) -> Self {
        Self {
            network,
            base_url: DEFAULT_BASE_URL.parse().expect("valid game URL"),
            clock: Arc::new(SystemClock),
            maps: OnceLock::new(),
            version: VersionCache::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_server(base_url: Url) -> Self {
        Self {
            base_url,
            ..Self::new(Arc::new(PlayerNetwork::new(Arc::default())))
        }
    }
}

struct Session {
    resources: Arc<Resources>,
    http: Client,
    executor: Rc<Executor>,
    bridge: WeakBridge,
    before_dispatch: Box<dyn Fn()>,
    server_lines: Cell<bool>,
    walk_speed: Cell<u32>,
    credentials: RefCell<Option<Credentials>>,
    preferences: skua::Preferences,
    login: RefCell<Login>,
    task: Cell<Option<AbortHandle>>,
    connection: RefCell<Option<Rc<Connection>>>,
    closing: RefCell<Option<SessionHandle>>,
}

impl Session {
    fn new(
        resources: Arc<Resources>,
        executor: Rc<Executor>,
        bridge: WeakBridge,
        before_dispatch: impl Fn() + 'static,
    ) -> reqwest::Result<Rc<Self>> {
        Ok(Rc::new(Self {
            http: resources.network.http()?,
            resources,
            executor,
            bridge,
            before_dispatch: Box::new(before_dispatch),
            server_lines: Cell::default(),
            walk_speed: Cell::new(crate::automation::game_settings::Settings::default().walk_speed),
            credentials: RefCell::default(),
            preferences: Default::default(),
            login: RefCell::default(),
            task: Cell::default(),
            connection: RefCell::default(),
            closing: RefCell::default(),
        }))
    }

    fn deliver(&self, event: Event) {
        if let Some(bridge) = self.bridge.upgrade() {
            (self.before_dispatch)();
            bridge.deliver(event);
        }
    }

    fn now(&self) -> i64 {
        self.resources.clock.now_ms()
    }

    fn submit(
        &self,
        future: impl Future<Output = std::result::Result<(), ActionError>> + 'static,
    ) -> std::result::Result<(), ActionError> {
        let mut pending = Box::pin(future);
        match pending
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(result) => result,
            Poll::Pending => {
                self.executor.spawn_local(async move {
                    if let Err(error) = pending.await {
                        tracing::debug!(%error, "session command failed");
                    }
                });
                Ok(())
            }
        }
    }
}

struct ProtocolBackend<'a> {
    session: &'a Rc<Session>,
    callback: &'static str,
}

impl ProtocolBackend<'_> {
    fn connection(&self) -> Result<Rc<Connection>> {
        self.session
            .connection
            .borrow()
            .clone()
            .ok_or(BridgeError::NotReady(self.callback))
    }

    fn read<T>(&self, read: impl FnOnce(&World) -> T) -> T {
        match self.session.connection.borrow().as_ref() {
            Some(link) => link.handle.with_world(read),
            None => read(&World::default()),
        }
    }

    fn error(&self, error: impl ToString) -> BridgeError {
        BridgeError::Threw {
            callback: self.callback,
            message: error.to_string(),
        }
    }

    fn send_once(
        &self,
        pending: fn(&client::ClientState) -> &Cell<bool>,
        command: impl AsyncFnOnce(&SessionHandle) -> std::result::Result<(), ActionError> + 'static,
    ) -> Result<()> {
        let link = self.connection()?;
        self.session
            .submit(async move {
                let active = pending(&link.client);
                if active.replace(true) {
                    return Err(ActionError::Pending);
                }
                let result = command(&link.handle).await;
                active.set(false);
                result
            })
            .map_err(|e| self.error(e))
    }

    fn send(
        &self,
        command: impl AsyncFnOnce(&SessionHandle) -> std::result::Result<(), ActionError> + 'static,
    ) -> Result<()> {
        let link = self.connection()?;
        self.session
            .submit(async move { command(&link.handle).await })
            .map_err(|e| self.error(e))
    }
}

fn optional(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn list(rows: impl Iterator<Item = Value>) -> Value {
    Value::List(rows.collect())
}

const RANK_POINTS: [u32; 10] = [
    0, 900, 3600, 10000, 22500, 44100, 78400, 129600, 202500, 302500,
];

fn rank(points: u32) -> i32 {
    RANK_POINTS.partition_point(|&threshold| threshold <= points) as i32
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn field(name: &'static str, value: impl Into<Value>) -> (&'static str, Value) {
    (name, value.into())
}

fn ids(value: &Value) -> impl Iterator<Item = i64> + '_ {
    let values = match value {
        Value::List(values) => values.as_slice(),
        _ => &[],
    };
    values.iter().filter_map(|v| match v {
        Value::Number(n) if n.fract() == 0. => Some(*n as i64),
        _ => None,
    })
}

impl Session {
    fn attach(self: &Rc<Self>, bridge: &crate::bridge::Bridge) {
        let session = Rc::downgrade(self);
        bridge.attach(move |callback, args| {
            let session = session.upgrade().ok_or(BridgeError::Stopped)?;
            crate::bridge::dispatch(
                &ProtocolBackend {
                    session: &session,
                    callback,
                },
                callback,
                args,
            )
        });
        self.deliver(Event::Loaded);
    }
}

#[cfg(test)]
mod testing;

#[cfg(test)]
mod tests;
