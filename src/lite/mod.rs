use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use mira_protocol::{
    Account, Api, Client, Credentials, Driver, Error, Event, Server, Update, World, wire,
};
use tokio::sync::{Notify, mpsc};

#[expect(
    clippy::large_enum_variant,
    reason = "dispatch synchronously to avoid boxing every packet"
)]
pub(crate) enum Notice<'a> {
    Connection(bool),
    Packet(Event<'a>),
}

// The player thread owns the client. Script calls can read a single row or issue
// an action immediately, without another task hop or a second copy of the world.
pub(crate) struct Session {
    api: Api,
    credentials: RefCell<Option<Credentials>>,
    account: RefCell<Option<Rc<Account>>>,
    server: RefCell<Option<String>>,
    game: RefCell<Option<Rc<RefCell<Client>>>>,
    connect: mpsc::Sender<Driver>,
    connections: RefCell<Option<mpsc::Receiver<Driver>>>,
    publish: Box<dyn Fn(Notice<'_>)>,
    changed: Notify,
    error: Cell<Option<Error>>,
    retry_at: Cell<Option<tokio::time::Instant>>,
    closing: Cell<bool>,
    bank_loading: Cell<bool>,
    quest_load: Cell<Option<tokio::time::Instant>>,
    pub(crate) capture: Cell<bool>,
}

impl Session {
    pub(crate) fn new(api: Api, publish: impl Fn(Notice<'_>) + 'static) -> Self {
        let (connect, rx) = mpsc::channel(1);
        Self {
            api,
            connect,
            connections: RefCell::new(Some(rx)),
            publish: Box::new(publish),
            credentials: RefCell::default(),
            account: RefCell::default(),
            server: RefCell::default(),
            game: RefCell::default(),
            changed: Notify::new(),
            error: Cell::default(),
            retry_at: Cell::default(),
            closing: Cell::default(),
            bank_loading: Cell::default(),
            quest_load: Cell::default(),
            capture: Cell::default(),
        }
    }

    pub(crate) fn client(&self) -> Option<Rc<RefCell<Client>>> {
        if self.closing.get() {
            return None;
        }
        self.game.borrow().clone()
    }

    pub(crate) fn read<T: Default>(&self, read: impl FnOnce(&World) -> T) -> T {
        self.client()
            .map(|c| read(&c.borrow().world))
            .unwrap_or_default()
    }

    pub(crate) fn act(&self, send: impl FnOnce(&mut Client) -> Result<(), Error>) -> bool {
        self.client()
            .is_some_and(|c| send(&mut c.borrow_mut()).is_ok())
    }

    pub(crate) fn connected(&self) -> bool {
        !self.closing.get() && self.game.borrow().is_some()
    }
    pub(crate) fn choosing(&self) -> bool {
        self.account
            .borrow()
            .as_ref()
            .is_some_and(|a| !a.servers.is_empty())
            && !self.connected()
    }
    pub(crate) fn credentials(&self) -> Option<Credentials> {
        self.credentials.borrow().clone()
    }
    pub(crate) fn username(&self) -> Option<String> {
        self.credentials
            .borrow()
            .as_ref()
            .map(|c| c.username.trim().to_owned())
    }
    pub(crate) fn server(&self) -> Option<String> {
        self.server.borrow().clone()
    }
    pub(crate) fn servers(&self) -> Vec<Server> {
        self.account
            .borrow()
            .as_ref()
            .map(|a| a.servers.clone())
            .unwrap_or_default()
    }
    pub(crate) fn kicked(&self) -> bool {
        self.retry_at
            .get()
            .is_some_and(|at| at > tokio::time::Instant::now())
    }

    pub(crate) fn failure(&self) -> Option<Error> {
        self.error.get().filter(|e| !e.retryable())
    }

    pub(crate) async fn login(&self, credentials: &Credentials) -> Result<(), Error> {
        self.finish().await;
        if let Some(at) = self.retry_at.get() {
            tokio::time::sleep_until(at).await;
            self.retry_at.set(None);
        }
        self.error.set(None);
        let account = self
            .api
            .login(credentials)
            .await
            .inspect_err(|e| self.error.set(Some(*e)))?;
        self.credentials.replace(Some(credentials.clone()));
        self.account.replace(Some(Rc::new(account)));
        Ok(())
    }

    pub(crate) async fn connect(&self, name: &str) -> Result<(), Error> {
        let account = self.account.borrow().clone().ok_or(Error::Closed)?;
        if self.connected() {
            return Err(Error::Unavailable);
        }
        self.error.set(None);
        let driver = Driver::connect(account, name)
            .await
            .inspect_err(|e| self.disconnected(Some(*e)))?;
        let client = driver.client();
        self.connect.try_send(driver).map_err(|_| Error::Closed)?;
        self.game.replace(Some(client));
        self.server.replace(Some(name.into()));
        let ready = tokio::time::timeout(Duration::from_secs(20), self.ready()).await;
        match ready {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.error.get().unwrap_or(Error::Closed)),
            Err(_) => {
                self.logout();
                Err(Error::Timeout)
            }
        }
    }

    pub(crate) fn running(&self) -> bool {
        self.game.borrow().is_some()
    }

    pub(crate) fn logout(&self) {
        self.account.take();
        if let Some(client) = self.client() {
            self.closing.set(true);
            client.borrow_mut().disconnect();
        }
        self.changed.notify_waiters();
    }

    pub(crate) async fn finish(&self) {
        self.logout();
        while self.game.borrow().is_some() {
            self.changed.notified().await;
        }
    }

    pub(crate) async fn ready(&self) -> bool {
        while self.connected() && !self.read(|w| w.ready) {
            self.changed.notified().await;
        }
        self.connected()
    }

    pub(crate) async fn changed(&self) {
        self.changed.notified().await;
    }

    pub(crate) async fn cooldown(&self, slot: usize) -> bool {
        while let Some(client) = self.client() {
            let left = client
                .borrow()
                .remaining(slot, tokio::time::Instant::now().into_std());
            if left.is_zero() {
                return client.borrow().world.ready;
            }
            // A refusal can roll the clock back before this deadline.
            let _ = tokio::time::timeout(left, self.changed()).await;
        }
        false
    }

    pub(crate) fn place(&self, cell: &str, pad: &str) -> bool {
        let Some(client) = self.client() else {
            return false;
        };
        client.borrow_mut().world.place(cell, pad);
        self.changed.notify_waiters();
        true
    }

    pub(crate) fn abandon(&self, quest: i32) -> bool {
        let removed = self
            .client()
            .is_some_and(|c| c.borrow_mut().world.accepted.remove(&quest));
        if removed {
            self.changed.notify_waiters();
        }
        removed
    }

    pub(crate) async fn request_quests(&self, ids: &[i32]) -> Result<(), Error> {
        use tokio::time::{Instant, sleep_until};
        while let Some(at) = self.quest_load.get().filter(|at| *at > Instant::now()) {
            sleep_until(at).await;
        }
        self.client().ok_or(Error::Closed)?.borrow().quests(ids)?;
        self.quest_load
            .set(Some(Instant::now() + Duration::from_millis(1500)));
        Ok(())
    }

    pub(crate) async fn load_bank(&self) -> bool {
        if self.read(|w| w.inventory.bank_loaded) {
            return true;
        }
        if !self.bank_loading.get() {
            if !self.act(Client::load_bank) {
                return false;
            }
            self.bank_loading.set(true);
        }
        while self.connected() && self.bank_loading.get() {
            self.changed.notified().await;
        }
        self.read(|w| w.inventory.bank_loaded)
    }

    pub(crate) fn inject(&self, text: &str) -> Result<(), Error> {
        let wrapped;
        let packet = match wire::parse(text) {
            Err(wire::Error::Json) => {
                wrapped = format!(r#"{{"t":"xt","b":{{"o":{text}}}}}"#);
                wire::parse(&wrapped)?
            }
            result => result?,
        };
        let client = self.client().ok_or(Error::Closed)?;
        let update = client
            .borrow_mut()
            .world
            .apply(&packet, std::time::Instant::now())?;
        self.event(Event::Incoming {
            raw: text,
            packet,
            update,
        });
        Ok(())
    }

    fn event(&self, event: Event<'_>) {
        match &event {
            Event::Incoming {
                update: Update::Ready,
                ..
            } => (self.publish)(Notice::Connection(true)),
            Event::Incoming {
                packet:
                    wire::Packet::Json {
                        cmd: "loadBank", ..
                    },
                ..
            }
            | Event::Bank(_) => self.bank_loading.set(false),
            _ => {}
        }
        self.changed.notify_waiters();
        (self.publish)(Notice::Packet(event));
    }

    fn disconnected(&self, error: Option<Error>) {
        if let Some(Error::Kicked(seconds)) = error {
            self.retry_at.set(Some(
                tokio::time::Instant::now() + Duration::from_secs(seconds.into()),
            ));
            self.account.take();
        }
        self.error.set(error);
    }

    pub(crate) async fn drive(&self, before: impl Fn()) {
        let mut rx = self.connections.take().unwrap();
        while let Some(driver) = rx.recv().await {
            let result = driver
                .run(|event| {
                    before();
                    self.event(event);
                })
                .await;
            self.disconnected(result.err());
            self.game.take();
            self.account.take();
            self.server.take();
            self.bank_loading.set(false);
            self.closing.set(false);
            self.changed.notify_waiters();
            (self.publish)(Notice::Connection(false));
        }
    }
}
