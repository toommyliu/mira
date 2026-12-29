use std::{
    cell::RefCell,
    future::{Future, pending},
    pin::Pin,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::{sleep_until, timeout},
};

use crate::{
    Account, Client, Error, MapFile, State, Update, VERSION_CHECK, World,
    actions::Command,
    wire::{self, Framer, Packet},
};

#[expect(
    clippy::large_enum_variant,
    reason = "dispatch is synchronous, so boxing would allocate on every incoming packet"
)]
pub enum Event<'a> {
    Incoming {
        raw: &'a str,
        packet: Packet<'a>,
        update: Update,
    },
    Outgoing(String),
    Map(bool),
    Bank(bool),
    Timer,
}

struct Socket {
    stream: BufReader<TcpStream>,
    frames: Framer,
}

impl Socket {
    async fn login(
        host: &str,
        port: u16,
        account: &Account,
        version: &str,
    ) -> Result<(Self, Login), Error> {
        let mut stream = TcpStream::connect((host, port))
            .await
            .map_err(|_| Error::Request)?;
        let _ = stream.set_nodelay(true);
        stream
            .write_all(VERSION_CHECK)
            .await
            .map_err(|_| Error::Closed)?;
        let mut socket = Self {
            stream: BufReader::new(stream),
            frames: Framer::default(),
        };
        socket
            .wait(|packet| match packet {
                Packet::System(s) if s.action == "apiOK" => Ok(Some(())),
                Packet::System(s) if s.action == "apiKO" => Err(Error::Version),
                _ => Ok(None),
            })
            .await?;
        socket
            .write(format!(
                "<msg t='sys'><body action='login' r='0'><login z='zone_master'>\
             <nick><![CDATA[SPIDER#0001~{}~{version}]]></nick>\
             <pword><![CDATA[{}]]></pword></login></body></msg>",
                account.username, account.token
            ))
            .await?;
        let login = socket
            .wait(|packet| match packet {
                Packet::Xt(xt) if xt.cmd == "loginResponse" => login_response(xt).map(Some),
                Packet::System(s) if s.action == "logKO" => Err(Error::Rejected),
                _ => Ok(None),
            })
            .await?;
        Ok((socket, login))
    }

    async fn wait<T>(
        &mut self,
        expected: impl Fn(Packet<'_>) -> Result<Option<T>, Error>,
    ) -> Result<T, Error> {
        loop {
            if let Some(reply) = self.read(|raw| expected(game_packet(raw)?)).await? {
                return Ok(reply);
            }
        }
    }

    async fn read<T>(&mut self, handle: impl FnOnce(&str) -> Result<T, Error>) -> Result<T, Error> {
        loop {
            let mut bytes = self.stream.fill_buf().await.map_err(|_| Error::Closed)?;
            if bytes.is_empty() {
                return Err(Error::Closed);
            }
            let before = bytes.len();
            let frame = self.frames.next(&mut bytes)?;
            let consumed = before - bytes.len();
            if let Some(frame) = frame {
                let result = wire::unpack(frame)
                    .map_err(Error::from)
                    .and_then(|raw| handle(&raw));
                self.stream.consume(consumed);
                return result;
            }
            self.stream.consume(consumed);
        }
    }

    async fn write(&mut self, mut frame: String) -> Result<String, Error> {
        frame.push('\0');
        timeout(
            Duration::from_secs(5),
            self.stream.get_mut().write_all(frame.as_bytes()),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Closed)?;
        frame.pop();
        Ok(frame)
    }
}

pub struct Driver {
    account: Rc<Account>,
    socket: Socket,
    client: Rc<RefCell<Client>>,
    requests: mpsc::Receiver<Command>,
    stop: oneshot::Receiver<()>,
}

enum Login {
    Accepted(i32),
    Version(String),
}

fn game_packet(raw: &str) -> Result<Packet<'_>, Error> {
    let packet = wire::parse(raw)?;
    if let Packet::Xt(xt) = &packet {
        match xt.cmd {
            "multiLoginWarning" => return Err(Error::MultiLogin),
            "logoutWarning" => {
                return Err(Error::Kicked(
                    xt.arg(1).and_then(|s| s.parse().ok()).unwrap_or_default(),
                ));
            }
            _ => {}
        }
    }
    Ok(packet)
}

fn login_response(xt: wire::Xt<'_>) -> Result<Login, Error> {
    if matches!(xt.arg(0), Some("true" | "1")) {
        return xt
            .arg(1)
            .and_then(|id| id.parse().ok())
            .filter(|id| *id > 0)
            .map(Login::Accepted)
            .ok_or(Error::Invalid);
    }
    let message = xt.arg(3).unwrap_or_default();
    if let Some((_, tail)) = message.split_once("requires AQW game version ") {
        let version = tail
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .unwrap_or_default()
            .trim_end_matches('.');
        if (1..=24).contains(&version.len()) {
            return Ok(Login::Version(version.to_owned()));
        }
    }
    if message.contains("Server is full") {
        return Err(Error::ServerFull);
    }
    if message.contains("Access will be restored shortly") {
        return Err(Error::Unavailable);
    }
    Err(Error::Rejected)
}

impl Driver {
    pub async fn connect(account: Rc<Account>, name: &str) -> Result<Self, Error> {
        let server = account
            .servers
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .ok_or(Error::UnknownServer)?;
        if !server.online {
            return Err(Error::Unavailable);
        }
        if !account.member && server.members {
            return Err(Error::MembersOnly);
        }
        if !account.member && server.full() {
            return Err(Error::ServerFull);
        }
        let (host, port) = server.address.as_ref().ok_or(Error::Unavailable)?;
        if [&account.username, &account.token]
            .iter()
            .any(|s| s.contains("]]>") || s.contains('\0'))
            || account.username.contains('~')
        {
            return Err(Error::Rejected);
        }
        let mut version = "5.33".to_owned();
        let mut retried = false;
        let (socket, user) = loop {
            let (socket, result) = timeout(
                Duration::from_secs(15),
                Socket::login(host.as_str(), *port, &account, &version),
            )
            .await
            .map_err(|_| Error::Timeout)??;
            match result {
                Login::Accepted(user) => break (socket, user),
                Login::Version(required) if !retried && required != version => {
                    version = required;
                    retried = true;
                }
                _ => return Err(Error::Version),
            }
        };
        let (send, requests) = mpsc::channel(128);
        let (shutdown, stop) = oneshot::channel();
        let client = Client::new(World::new(user, &account.username), send, shutdown);
        client.xt("firstJoin", 1, &[])?;
        client.command(&["ignoreList", "$clearAll"])?;
        Ok(Self {
            account,
            socket,
            client: Rc::new(RefCell::new(client)),
            requests,
            stop,
        })
    }

    pub fn client(&self) -> Rc<RefCell<Client>> {
        self.client.clone()
    }

    pub async fn run(mut self, mut emit: impl FnMut(Event<'_>)) -> Result<(), Error> {
        let result = self.serve(&mut emit).await;
        if result.is_ok() {
            let logout = wire::xt("cmd", 1, &["logout"])?;
            if let Ok(Ok(frame)) =
                timeout(Duration::from_millis(500), self.socket.write(logout)).await
            {
                emit(Event::Outgoing(frame));
            }
        }
        self.client.borrow_mut().world.ready = false;
        result
    }

    async fn serve(&mut self, emit: &mut impl FnMut(Event<'_>)) -> Result<(), Error> {
        let mut map: Option<Job<Arc<MapFile>>> = None;
        let mut bank: Option<Job<(u64, Vec<u8>)>> = None;
        let client = &self.client;
        let account = &self.account;
        loop {
            let due = client.borrow().deadline();
            tokio::select! {
                // Drain queued writes before packets or deadlines can enqueue replies.
                biased;
                _ = &mut self.stop => return Ok(()),
                Some(cmd) = self.requests.recv() => match cmd {
                    Command::Wake => {},
                    Command::Write(frame) => {
                        let frame = self.socket.write(frame).await?;
                        emit(Event::Outgoing(frame));
                    }
                    Command::Bank(epoch, id) => {
                        bank = Some(Box::pin(async move { Ok((epoch, account.bank(id).await?)) }));
                    }
                },
                _ = until(due) => {
                    client.borrow_mut().tick(now())?;
                    emit(Event::Timer);
                },
                result = finish(&mut map) => {
                    map = None;
                    let loaded = result.is_ok();
                    {
                        let mut client=client.borrow_mut();
                        client.world.room.map = result.ok();
                        if let Some(id)=client.door.take() && loaded {
                            client.follow_door(id)?;
                        }
                    }
                    emit(Event::Map(loaded));
                }
                result = finish(&mut bank) => {
                    bank = None;
                    let loaded = result.is_ok_and(|(epoch, bytes)| {
                        client.borrow_mut().world.inventory.replace_bank(epoch, &bytes).unwrap_or(false)
                    });
                    emit(Event::Bank(loaded));
                }
                result = self.socket.read(|raw| {
                    let packet = game_packet(raw)?;
                    let update = receive(&mut client.borrow_mut(), &packet, now())?;
                    let needs_map = matches!(update, Update::Area);
                    emit(Event::Incoming { raw, packet, update });
                    Ok(needs_map)
                }) => match result {
                    Ok(true) => {
                        let file = client.borrow().world.room.file.clone();
                        map = Some(Box::pin(async move { account.api.map(&file).await }));
                    }
                    Ok(false) | Err(Error::Action) => {}
                    Err(Error::Packet(e)) if e != wire::Error::TooLarge => {
                        tracing::warn!(%e, "ignored unreadable game packet");
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }
}

type Job<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + 'a>>;

async fn finish<T>(job: &mut Option<Job<'_, T>>) -> Result<T, Error> {
    match job {
        Some(future) => future.await,
        None => pending().await,
    }
}

fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => sleep_until(at.into()).await,
        None => pending().await,
    }
}

pub(crate) fn receive(
    client: &mut Client,
    packet: &Packet<'_>,
    now: Instant,
) -> Result<Update, Error> {
    let alive = client.world.me.state != Some(State::Dead);
    let update = client.world.apply(packet, now)?;
    let uid = client.world.me.user_id;
    match &update {
        Update::Area => {
            client.cancel_auto();
            client.door = None;
            let w = &mut client.world;
            client.spawn = Some((w.me.cell.clone(), w.me.pad.clone()));
            if let Some((map, cell, pad)) = client.landing.take()
                && w.room.custom_entry
                && (map.eq_ignore_ascii_case(&w.room.name)
                    || map.eq_ignore_ascii_case(w.room.map_name()))
                && !w.room.locked(&cell)
            {
                w.place(&cell, &pad);
            }
            let w = &client.world;
            client.room("moveToCell", &[&w.me.cell, &w.me.pad])?;
            if !w.ready {
                client.room("retrieveUserData", &[&uid.to_string()])?;
            }
            client.cellmates()?;
        }
        Update::Character if !client.world.ready => {
            client.room("retrieveInventory", &[&uid.to_string()])?
        }
        Update::Class => client.reset_class(),
        Update::Door(id) => client.follow_door(*id)?,
        Update::Respawn(destination) => {
            client.respawn = None;
            if let Some((cell, pad)) = destination.as_ref().or(client.spawn.as_ref()).cloned() {
                client.jump(&cell, &pad)?;
            }
        }
        Update::Combat(_) | Update::Result(_) => client.acknowledge(&update),
        _ => {}
    }
    if client.world.me.state != Some(State::Dead) {
        client.respawn = None;
    } else if alive {
        client.untarget();
        client.respawn = Some(now + Duration::from_secs(10));
    }
    Ok(update)
}
