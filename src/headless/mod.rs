mod auth;
mod pump;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use futures::future::AbortHandle;
use mira_protocol::{
    Clock, World,
    auth::VersionCache,
    map_cache::MapCache,
    session::{ActionError, SessionHandle},
};
use reqwest::{Client, Url};

use crate::{
    bridge::{BridgeError, Event, WeakBridge},
    domain::auth::Credentials,
    session::Executor,
};
use auth::Login;
use pump::Connection;

type Result<T> = std::result::Result<T, BridgeError>;

struct Config {
    base_url: Url,
    http: Client,
    clock: Arc<dyn Clock>,
}

struct Session {
    config: Config,
    maps: MapCache,
    version: VersionCache,
    executor: Rc<Executor>,
    bridge: WeakBridge,
    before_dispatch: Box<dyn Fn()>,
    server_lines: Cell<bool>,
    credentials: RefCell<Option<Credentials>>,
    login: RefCell<Login>,
    task: Cell<Option<AbortHandle>>,
    connection: RefCell<Option<Rc<Connection>>>,
    closing: RefCell<Option<SessionHandle>>,
}

impl Session {
    fn new(
        config: Config,
        executor: Rc<Executor>,
        bridge: WeakBridge,
        before_dispatch: impl Fn() + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            maps: MapCache::new(config.http.clone(), config.base_url.clone()),
            config,
            executor,
            bridge,
            before_dispatch: Box::new(before_dispatch),
            version: VersionCache::default(),
            server_lines: Cell::default(),
            credentials: RefCell::default(),
            login: RefCell::default(),
            task: Cell::default(),
            connection: RefCell::default(),
            closing: RefCell::default(),
        })
    }

    fn deliver(&self, event: Event) {
        if let Some(bridge) = self.bridge.upgrade() {
            (self.before_dispatch)();
            bridge.deliver(event);
        }
    }

    fn now(&self) -> i64 {
        self.config.clock.now_ms()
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

#[cfg(test)]
mod testing;
