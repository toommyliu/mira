use std::collections::VecDeque;
use std::io;
use std::range::Range;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, mpsc::error::TrySendError, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

use crate::auth::{self, LoginTicket, ServerInfo, ServerRefusal, Token, resolve_server_addr};
use crate::encode::{self, Action, ActionId, Boost, EncodeError, Target};
use crate::map_cache::{MapCache, MapResult};
use crate::world::{BankSnapshot, CellMove, LoginFailure, is_slowdown};
use crate::{
    AreaId, Clock, DecodeError, EntityId, Framer, ItemId, MAX_FRAME_BYTES, MapItemId, Message,
    MonMapId, QuestId, ShopId, ShopItemId, World, WorldEvent, parse, unpack,
    wire::{self, Outbound},
};

const QUEUE_LIMIT: usize = 64;
const EVENT_QUEUE_LIMIT: usize = 4096;
const USER_DATA_BATCH_SIZE: usize = 50;
const SLOW_GAP: Duration = Duration::from_millis(350);
const SLOW_HOLD: Duration = Duration::from_secs(30);
const AGGRO_REPEAT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Handshaking,
    LoggingIn,
    Loading,
    Ready,
    Closed(DisconnectReason),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DisconnectReason {
    #[error("logged out")]
    LoggedOut,
    #[error("logged in elsewhere")]
    LoggedInElsewhere,
    #[error("kicked for {secs} seconds")]
    Kicked { secs: u32 },
    #[error("server requires game version {0}")]
    VersionRejected(String),
    #[error("SmartFox API version 157 rejected")]
    ApiVersionRejected,
    #[error("server unavailable: {0}")]
    ServerUnavailable(String),
    #[error("login rejected: {0}")]
    Rejected(String),
    #[error("temporarily locked out: {0}")]
    LockedOut(String),
    #[error("connection lost: {0}")]
    ConnectionLost(String),
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl DisconnectReason {
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Kicked { .. }
                | Self::LockedOut(_)
                | Self::ConnectionLost(_)
                | Self::ServerUnavailable(_)
        )
    }
}

impl From<io::Error> for DisconnectReason {
    fn from(error: io::Error) -> Self {
        Self::ConnectionLost(error.to_string())
    }
}

impl From<ServerRefusal> for DisconnectReason {
    fn from(reason: ServerRefusal) -> Self {
        let message = reason.message().into();
        match reason {
            ServerRefusal::MembersOnly => Self::Rejected(message),
            ServerRefusal::Offline | ServerRefusal::Full => Self::ServerUnavailable(message),
        }
    }
}

pub struct Packet {
    pub text: String,
    /// The decoded command and byte range of the original JSON body in `text`.
    pub json: Option<(String, Range<usize>)>,
}

fn json_body(text: &str, message: Message<'_>) -> Option<(String, Range<usize>)> {
    let Message::Json { cmd, data } = message else {
        return None;
    };
    let range = text
        .substr_range(data.get())
        .expect("the body borrows from the packet");
    Some((cmd.into_owned(), range))
}

pub enum SessionEvent {
    Phase(Phase),
    Inbound(Packet, Option<CellMove>),
    Injected(Packet, Option<CellMove>),
    Outbound(String),
    World(WorldEvent),
    MapLoaded,
    MapFailed,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ActionError {
    #[error("session is closed")]
    Closed,
    #[error("character is not ready")]
    NotReady,
    #[error("outbound queue is full")]
    QueueFull,
    #[error("action superseded")]
    Superseded,
    #[error("skill unavailable")]
    SkillUnavailable,
    #[error("item not found")]
    MissingItem,
    #[error("listing not found")]
    MissingListing,
    #[error("request already pending")]
    Pending,
    #[error("bank load failed: {0}")]
    BankLoad(String),
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
}

type Outcome = Result<(), ActionError>;
pub type SessionEvents = mpsc::Receiver<SessionEvent>;

#[derive(Clone)]
pub struct SessionHandle {
    world: Arc<RwLock<World>>,
    clock: Arc<dyn Clock>,
    phase: watch::Receiver<Phase>,
    shutdown: watch::Sender<()>,
    commands: mpsc::Sender<DriverInput>,
}

enum DriverInput {
    Request(Request),
    Injected(Packet, Vec<WorldEvent>),
}

struct Request {
    room: AreaId,
    command: Command,
    reply: oneshot::Sender<Outcome>,
}

enum Command {
    Send(String, Outbound),
    Cast {
        id: ActionId,
        slot: String,
        item: Option<ItemId>,
        targets: Vec<Target>,
    },
    Buy(ShopItemId, u32),
    Sell(ItemId, u32),
    Remove(ItemId, u32),
    Deposit(ItemId),
    Withdraw(ItemId),
    Swap(ItemId, ItemId),
    LoadBank,
}

impl SessionHandle {
    pub fn connect(
        ticket: &LoginTicket,
        server: &ServerInfo,
        version: String,
        maps: MapCache,
        clock: Arc<dyn Clock>,
    ) -> (Self, SessionEvents) {
        let (events, rx) = mpsc::channel(EVENT_QUEUE_LIMIT);
        let closed = events.clone().try_reserve_owned().unwrap();
        let (phase, state) = watch::channel(Phase::Connecting);
        let (shutdown, stop) = watch::channel(());
        let (commands, requests) = mpsc::channel(QUEUE_LIMIT);
        let handle = Self {
            world: Arc::default(),
            clock: clock.clone(),
            phase: state,
            shutdown,
            commands,
        };
        let mut driver = Driver {
            world: handle.world.clone(),
            token: ticket.token.clone(),
            phase,
            events,
            requests,
            clock,
            maps,
            loading: JoinSet::new(),
            effects: Vec::new(),
            outbox: Outbox::default(),
        };
        let server = server.clone();
        let username = ticket.username.clone();
        let member = ticket.member;
        tokio::spawn(async move {
            let reason = match server.refusal(member) {
                Some(reason) => reason.into(),
                None => driver.run(stop, server, username, version, member).await,
            };
            let phase = Phase::Closed(reason);
            driver.phase.send_replace(phase.clone());
            closed.send(SessionEvent::Phase(phase));
        });
        (handle, rx)
    }

    pub fn phase(&self) -> Phase {
        self.phase.borrow().clone()
    }

    pub fn with_world<T>(&self, read: impl FnOnce(&World) -> T) -> T {
        read(&self.world.read().unwrap())
    }

    pub fn close(&self) {
        let _ = self.shutdown.send(());
    }

    pub async fn closed(&self) -> DisconnectReason {
        let mut phase = self.phase.clone();
        loop {
            if let Phase::Closed(reason) = &*phase.borrow_and_update() {
                return reason.clone();
            }
            if phase.changed().await.is_err() {
                return DisconnectReason::ConnectionLost("session task stopped".into());
            }
        }
    }

    fn ready(&self) -> Outcome {
        match &*self.phase.borrow() {
            Phase::Ready => Ok(()),
            Phase::Closed(_) => Err(ActionError::Closed),
            _ => Err(ActionError::NotReady),
        }
    }

    fn room(&self) -> Result<AreaId, ActionError> {
        self.ready()?;
        self.with_world(|w| w.room.id).ok_or(ActionError::NotReady)
    }

    async fn submit(&self, command: Command) -> Outcome {
        self.dispatch(self.room()?, command)?.await
    }

    async fn send(&self, build: impl FnOnce(AreaId) -> Result<String, EncodeError>) -> Outcome {
        let room = self.room()?;
        self.dispatch(room, Command::send(build(room)?))?.await
    }

    fn reserve(&self) -> Result<mpsc::Permit<'_, DriverInput>, ActionError> {
        self.commands.try_reserve().map_err(|e| match e {
            TrySendError::Full(_) => ActionError::QueueFull,
            TrySendError::Closed(_) => ActionError::Closed,
        })
    }

    fn dispatch(
        &self,
        room: AreaId,
        command: Command,
    ) -> Result<impl Future<Output = Outcome> + use<>, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.reserve()?.send(DriverInput::Request(Request {
            room,
            command,
            reply,
        }));
        Ok(async move { rx.await.unwrap_or(Err(ActionError::Closed)) })
    }

    fn queue_action<F: FnOnce(ActionId) -> Command>(
        &self,
        build: F,
    ) -> Result<(ActionId, impl Future<Output = Outcome> + use<F>), ActionError> {
        self.ready()?;
        let mut w = self.world.write().unwrap();
        let room = w.room.id.ok_or(ActionError::NotReady)?;
        let id = w.next_action;
        let command = build(id);
        if let Command::Cast { slot, .. } = &command
            && !w.skills.ready(slot, self.clock.now_ms())
        {
            return Err(ActionError::SkillUnavailable);
        }
        let sent = self.dispatch(room, command)?;
        w.next_action = id.next();
        Ok((id, sent))
    }

    pub async fn send_raw(&self, text: &str) -> Outcome {
        let text = text.strip_suffix('\0').unwrap_or(text);
        if text.is_empty() || text.len() > MAX_FRAME_BYTES || text.contains('\0') {
            return Err(EncodeError::Argument.into());
        }
        let command = Command::send(format!("{text}\0"));
        if matches!(command, Command::Send(_, Outbound::Gar { .. })) {
            let (_, sent) = self.queue_action(|_| command)?;
            return sent.await;
        }
        self.submit(command).await
    }

    pub fn inject_client_packet(&self, text: &str) -> Outcome {
        self.room()?;
        let text = text.strip_suffix('\0').unwrap_or(text);
        let message = parse(text)?;
        let permit = self.reserve()?;
        let owned = text.to_owned();
        let mut world = self.world.write().unwrap();
        let effects = world.apply(&message, self.clock.now_ms());
        let packet = Packet {
            text: owned,
            json: json_body(text, message),
        };
        permit.send(DriverInput::Injected(packet, effects));
        Ok(())
    }

    pub async fn move_to_cell(&self, cell: &str, pad: &str) -> Outcome {
        self.send(|joined| encode::move_to_cell(joined, cell, pad))
            .await
    }

    pub async fn walk(&self, x: i32, y: i32, speed: u32) -> Outcome {
        self.send(|joined| Ok(encode::walk(joined, x, y, speed)))
            .await
    }

    pub async fn join_map(&self, map: &str) -> Outcome {
        let packet = self.with_world(|w| encode::transfer(&w.username, map))?;
        self.submit(Command::send(packet)).await
    }

    pub async fn go_to_player(&self, name: &str) -> Outcome {
        self.submit(Command::send(encode::goto(name)?)).await
    }

    pub async fn house(&self, name: &str) -> Outcome {
        self.submit(Command::send(encode::house(name)?)).await
    }

    pub async fn afk(&self, away: bool) -> Outcome {
        self.submit(Command::send(encode::afk(away))).await
    }

    pub async fn res_player_timed(&self, user: EntityId) -> Outcome {
        self.send(|room| Ok(encode::res_player_timed(room, user)))
            .await
    }

    pub fn set_target(&self, target: Option<Target>) -> Outcome {
        self.ready()?;
        self.world.write().unwrap().target = target;
        Ok(())
    }

    pub fn jump_local(&self, cell: &str, pad: &str) -> Outcome {
        self.ready()?;
        self.world.write().unwrap().jump_local(cell, pad);
        Ok(())
    }

    pub async fn jump_door(&self, id: i64) -> Outcome {
        self.send(|joined| Ok(encode::mtcid(joined, id))).await
    }

    pub async fn cast_skill(&self, action: Action<'_>, targets: &[Target]) -> Outcome {
        let (_, sent) = self.queue_cast(action, targets.to_vec())?;
        sent.await
    }

    pub fn queue_cast(
        &self,
        action: Action<'_>,
        targets: Vec<Target>,
    ) -> Result<(ActionId, impl Future<Output = Outcome> + use<>), ActionError> {
        let (slot, item) = match action {
            Action::Skill(slot) => (slot, None),
            Action::Item(id) => (encode::CONSUMABLE_SLOT, Some(id)),
        };
        let slot = slot.into();
        self.queue_action(move |id| Command::Cast {
            id,
            slot,
            item,
            targets,
        })
    }

    pub async fn aggro(&self, monsters: &[MonMapId]) -> Outcome {
        let mut ids = monsters.to_vec();
        ids.sort_unstable();
        ids.dedup();
        self.send(|joined| encode::aggro_mon(joined, &ids)).await
    }

    pub async fn rest(&self) -> Outcome {
        self.submit(Command::send(encode::rest_request().into()))
            .await
    }

    pub async fn get_monster_drops(&self, monster: MonMapId) -> Outcome {
        self.send(|room| Ok(encode::get_monster_drops(room, monster)))
            .await
    }

    pub fn abandon_quest(&self, id: QuestId) -> Result<bool, ActionError> {
        self.ready()?;
        Ok(self.world.write().unwrap().accepted_quests.remove(&id))
    }

    pub fn forget_quests(&self) -> Outcome {
        self.ready()?;
        let mut world = self.world.write().unwrap();
        world.quests.clear();
        world.accepted_quests.clear();
        Ok(())
    }

    pub fn close_shop(&self, id: ShopId) -> Result<bool, ActionError> {
        self.ready()?;
        Ok(self
            .world
            .write()
            .unwrap()
            .shop
            .take_if(|shop| id.0 <= 0 || id == shop.id)
            .is_some())
    }

    pub fn unequip_consumable(&self, id: ItemId) -> Outcome {
        self.ready()?;
        let mut w = self.world.write().unwrap();
        let item = w
            .inventory
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or(ActionError::MissingItem)?;
        item.equipped = false;
        if let Some(slot) = w.skills.active.get_mut(encode::CONSUMABLE_SLOT)
            && slot.item == Some(id)
        {
            slot.item = None;
            w.skills.consumable_pending_since = None;
        }
        Ok(())
    }

    pub fn reject_drop(&self, item: ItemId) -> Outcome {
        self.ready()?;
        if self.world.write().unwrap().inventory.reject_drop(item) {
            Ok(())
        } else {
            Err(ActionError::MissingItem)
        }
    }

    pub async fn get_drop(&self, item: ItemId) -> Outcome {
        self.send(|joined| Ok(encode::get_drop(joined, item))).await
    }

    pub async fn get_map_item(&self, item: MapItemId) -> Outcome {
        self.send(|joined| Ok(encode::get_map_item(joined, item)))
            .await
    }

    pub async fn accept_quest(&self, quest: QuestId) -> Outcome {
        self.send(|joined| Ok(encode::accept_quest(joined, quest)))
            .await
    }

    pub async fn load_quests(&self, quests: &[QuestId]) -> Outcome {
        self.send(|joined| encode::get_quests(joined, quests)).await
    }

    pub async fn complete_quest(
        &self,
        quest: QuestId,
        reward: Option<ItemId>,
        special: bool,
        times: u32,
    ) -> Outcome {
        self.send(|joined| encode::try_quest_complete(joined, quest, reward, special, times))
            .await
    }

    pub async fn load_shop(&self, shop: ShopId) -> Outcome {
        self.send(|joined| Ok(encode::load_shop(joined, shop)))
            .await
    }

    pub async fn load_hair_shop(&self, shop: ShopId) -> Outcome {
        self.send(|joined| Ok(encode::load_hair_shop(joined, shop)))
            .await
    }

    pub async fn buy_item(&self, listing: ShopItemId, qty: u32) -> Outcome {
        self.submit(Command::Buy(listing, qty)).await
    }

    pub async fn sell_item(&self, item: ItemId, qty: u32) -> Outcome {
        self.submit(Command::Sell(item, qty)).await
    }

    pub async fn remove_item(&self, item: ItemId, qty: u32) -> Outcome {
        self.submit(Command::Remove(item, qty)).await
    }

    pub async fn enhance_item_shop(
        &self,
        items: &[ItemId],
        enhancement: ItemId,
        shop: ShopId,
    ) -> Outcome {
        self.send(|joined| encode::enhance_item_shop(joined, items, enhancement, shop))
            .await
    }

    pub async fn enhance_item_local(&self, item: ItemId, enhancement: ItemId) -> Outcome {
        self.send(|joined| Ok(encode::enhance_item_local(joined, item, enhancement)))
            .await
    }

    pub async fn bank_from_inv(&self, item: ItemId) -> Outcome {
        self.submit(Command::Deposit(item)).await
    }

    pub async fn bank_to_inv(&self, item: ItemId) -> Outcome {
        self.submit(Command::Withdraw(item)).await
    }

    pub async fn bank_swap_inv(&self, inv: ItemId, bank: ItemId) -> Outcome {
        self.submit(Command::Swap(inv, bank)).await
    }

    pub async fn load_bank(&self) -> Outcome {
        self.submit(Command::LoadBank).await
    }

    pub async fn equip_item(&self, item: ItemId) -> Outcome {
        self.send(|joined| Ok(encode::equip_item(joined, item)))
            .await
    }

    pub async fn unequip_item(&self, item: ItemId) -> Outcome {
        self.send(|joined| Ok(encode::unequip_item(joined, item)))
            .await
    }

    pub async fn wear_item(&self, item: ItemId) -> Outcome {
        self.send(|joined| Ok(encode::wear_item(joined, item)))
            .await
    }

    pub async fn unwear_item(&self, slot: &str) -> Outcome {
        self.send(|joined| encode::unwear_item(joined, slot)).await
    }

    pub async fn equip_loadout(&self, name: &str, keep_colors: bool) -> Outcome {
        self.send(|room| encode::equip_loadout(room, name, keep_colors))
            .await
    }

    pub async fn wear_loadout(&self, name: &str, keep_colors: bool) -> Outcome {
        self.send(|room| encode::wear_loadout(room, name, keep_colors))
            .await
    }

    pub async fn geia(&self, link: &str, meta: Option<&str>, item: ItemId) -> Outcome {
        self.send(|room| encode::geia(room, link, meta, item)).await
    }

    pub async fn end_boost(&self, boost: Boost) -> Outcome {
        self.submit(Command::send(encode::end_boost(AreaId(-1), boost)))
            .await
    }

    pub async fn use_item(&self, item: ItemId, room: Option<AreaId>) -> Outcome {
        self.send(|joined| Ok(encode::use_item(room.unwrap_or(joined), item)))
            .await
    }
}

impl Command {
    fn send(packet: String) -> Self {
        let kind = wire::outbound(&packet);
        Self::Send(packet, kind)
    }

    fn encode(self, w: &World, room: AreaId, now: i64) -> Result<String, ActionError> {
        if w.room.id != Some(room) {
            return Err(ActionError::Superseded);
        }
        let inv = &w.inventory;
        let held = |id| inv.item(id).ok_or(ActionError::MissingItem);
        let banked = |id| {
            inv.bank
                .iter()
                .find(|i| i.id == id)
                .ok_or(ActionError::MissingItem)
        };
        let stack = |id| {
            held(id)?
                .char_item_id
                .filter(|id| id.0 > 0)
                .ok_or(ActionError::Encode(EncodeError::MissingCharItem))
        };
        Ok(match self {
            Self::LoadBank => unreachable!(),
            Self::Send(packet, _) => packet,
            Self::Cast {
                id,
                slot,
                item,
                targets,
            } => {
                if !w.skills.ready(&slot, now) {
                    return Err(ActionError::SkillUnavailable);
                }
                let skill = item.map_or(Action::Skill(&slot), Action::Item);
                encode::gar(id, skill, &targets)?
            }
            Self::Buy(id, qty) => {
                if w.purchase_pending(now) {
                    return Err(ActionError::Pending);
                }
                let shop = w.shop.as_ref().ok_or(ActionError::MissingListing)?;
                let row = shop
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .ok_or(ActionError::MissingListing)?;
                encode::buy_item(room, row.purchase(shop.id), qty)?
            }
            Self::Sell(id, qty) => encode::sell_item(room, id, qty, stack(id)?)?,
            Self::Remove(id, qty) => encode::remove_item(room, id, stack(id)?, qty)?,
            Self::Deposit(id) => {
                encode::bank_from_inv(room, held(id)?.bank_item(), inv.bank_space())?
            }
            Self::Withdraw(id) => encode::bank_to_inv(room, id, banked(id)?.bank_item().stack),
            Self::Swap(from, to) => encode::bank_swap_inv(
                room,
                held(from)?.bank_item(),
                banked(to)?.bank_item(),
                inv.bank_space(),
            )?,
        })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Lane {
    Consumable,
    Walk,
    Normal,
    Aggro,
}

impl Command {
    fn lane(&self) -> Lane {
        match self {
            Self::Cast { item: Some(_), .. } | Self::Send(_, Outbound::Gar { priority: true }) => {
                Lane::Consumable
            }
            Self::Send(_, Outbound::Walk) => Lane::Walk,
            Self::Send(_, Outbound::Aggro) => Lane::Aggro,
            _ => Lane::Normal,
        }
    }
}

#[derive(Default)]
struct Outbox {
    queue: VecDeque<Request>,
    last_aggro: Option<(String, Instant)>,
    slow_until: Option<Instant>,
    resume: Option<Instant>,
}

impl Outbox {
    fn slow_down(&mut self) {
        let now = Instant::now();
        self.slow_until = Some(now + SLOW_HOLD);
        self.resume = Some(now + SLOW_GAP);
    }

    fn sent(&mut self, lane: Lane, packet: String) {
        let now = Instant::now();
        if lane == Lane::Aggro {
            self.last_aggro = Some((packet, now));
        }
        self.resume = self
            .slow_until
            .filter(|end| *end > now)
            .map(|end| end.min(now + SLOW_GAP));
    }

    fn enqueue(&mut self, request: Request) {
        let lane = request.command.lane();
        if let Command::Send(text, Outbound::Aggro) = &request.command {
            let repeated = self
                .last_aggro
                .as_ref()
                .is_some_and(|(last, at)| last == text && at.elapsed() < AGGRO_REPEAT);
            if repeated
                || self
                    .queue
                    .iter()
                    .any(|r| matches!(&r.command, Command::Send(s, Outbound::Aggro) if s == text))
            {
                let _ = request.reply.send(Err(ActionError::Superseded));
                return;
            }
        }
        if lane == Lane::Walk
            && let Some(old) = self
                .queue
                .iter_mut()
                .find(|r| r.command.lane() == Lane::Walk)
        {
            let previous = std::mem::replace(old, request);
            let _ = previous.reply.send(Err(ActionError::Superseded));
            return;
        }
        if self.queue.len() >= QUEUE_LIMIT {
            let _ = request.reply.send(Err(ActionError::QueueFull));
            return;
        }
        let index = self.queue.partition_point(|r| r.command.lane() <= lane);
        self.queue.insert(index, request);
    }
}

struct BankLoad {
    epoch: u64,
    result: Result<BankSnapshot, auth::AuthError>,
    reply: oneshot::Sender<Outcome>,
}

struct Driver {
    world: Arc<RwLock<World>>,
    token: Token,
    phase: watch::Sender<Phase>,
    events: mpsc::Sender<SessionEvent>,
    requests: mpsc::Receiver<DriverInput>,
    clock: Arc<dyn Clock>,
    maps: MapCache,
    loading: JoinSet<(AreaId, String, MapResult)>,
    effects: Vec<WorldEvent>,
    outbox: Outbox,
}

impl Driver {
    fn emit(&self, event: SessionEvent) -> Result<(), DisconnectReason> {
        match self.events.try_send(event) {
            Ok(()) | Err(TrySendError::Closed(_)) => Ok(()),
            Err(TrySendError::Full(_)) => Err(DisconnectReason::ConnectionLost(
                "event queue overflow".into(),
            )),
        }
    }

    fn transition(&self, phase: Phase) -> Result<(), DisconnectReason> {
        self.phase.send_replace(phase.clone());
        self.emit(SessionEvent::Phase(phase))
    }

    async fn run(
        &mut self,
        mut stop: watch::Receiver<()>,
        server: ServerInfo,
        username: String,
        mut version: String,
        member: bool,
    ) -> DisconnectReason {
        let mut retries = 0;
        loop {
            self.world.write().unwrap().member_days = if member { 0 } else { -1 };
            if let Err(reason) = self.transition(Phase::Connecting) {
                return reason;
            }
            let login = match encode::login(&username, &version, &self.token.0) {
                Ok(packet) => packet,
                Err(e) => return DisconnectReason::Protocol(e.to_string()),
            };
            let connect = async {
                let addr = resolve_server_addr(&server.host, server.port).await?;
                let stream = TcpStream::connect(addr).await?;
                stream.set_nodelay(true)?;
                socket2::SockRef::from(&stream).set_tcp_keepalive(
                    &socket2::TcpKeepalive::new()
                        .with_time(Duration::from_secs(60))
                        .with_interval(Duration::from_secs(15)),
                )?;
                Ok::<_, io::Error>(stream)
            };
            let mut stream = tokio::select! {
                biased;
                _ = stop.changed() => return DisconnectReason::LoggedOut,
                result = timeout(Duration::from_secs(15), connect) => match result {
                    Ok(Ok(stream)) => stream,
                    Ok(Err(e)) => return e.into(),
                    Err(_) => return DisconnectReason::ConnectionLost("connection timed out".into()),
                }
            };
            let reason = tokio::select! {
                biased;
                _ = stop.changed() => {
                    let _ = timeout(Duration::from_millis(500), async {
                        self.write(&mut stream, encode::logout()).await?;
                        stream.shutdown().await?;
                        Ok::<_, DisconnectReason>(())
                    }).await;
                    return DisconnectReason::LoggedOut;
                }
                result = self.drive(&mut stream, login) => result.err().unwrap_or(DisconnectReason::LoggedOut),
            };
            drop(stream);
            match reason {
                DisconnectReason::VersionRejected(required)
                    if retries < 3 && *self.phase.borrow() == Phase::LoggingIn =>
                {
                    retries += 1;
                    version = required;
                    self.world.write().unwrap().reset_session();
                }
                reason => return reason,
            }
        }
    }

    async fn drive(
        &mut self,
        stream: &mut TcpStream,
        login: String,
    ) -> Result<(), DisconnectReason> {
        self.transition(Phase::Handshaking)?;
        self.write(stream, encode::version_check()).await?;
        let mut startup = Startup {
            login: Some(login),
            joined: false,
            packets: Vec::new(),
        };
        let mut framer = Framer::default();
        let mut bank = JoinSet::new();
        let mut buf = [0; 8192];
        let deadline = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(deadline);
        loop {
            let resume = self.outbox.resume;
            tokio::select! {
                _ = &mut deadline, if *self.phase.borrow() != Phase::Ready => {
                    return Err(DisconnectReason::ConnectionLost("character load timed out".into()));
                }
                read = stream.read(&mut buf) => {
                    let len = read?;
                    if len == 0 {
                        return Err(DisconnectReason::ConnectionLost("server closed the socket".into()));
                    }
                    let mut result = Ok(());
                    framer.push(&buf[..len], |frame| {
                        if result.is_ok() {
                            result = self.receive(frame, &mut startup);
                        }
                    }).map_err(|e| DisconnectReason::Protocol(e.to_string()))?;
                    result?;
                    for packet in startup.packets.drain(..) {
                        self.write(stream, &packet).await?;
                    }
                }
                Some(request) = self.requests.recv() => {
                    self.enqueue(request, &mut bank)?;
                    for _ in 1..QUEUE_LIMIT {
                        let Ok(request) = self.requests.try_recv() else { break };
                        self.enqueue(request, &mut bank)?;
                    }
                }
                Some(Ok(load)) = bank.join_next(), if !bank.is_empty() => {
                    self.finish_bank_load(load)?;
                }
                _ = async { if let Some(at) = resume { sleep_until(at).await } }, if !self.outbox.queue.is_empty() => {
                    let request = self.outbox.queue.pop_front().unwrap();
                    self.send_request(stream, request).await?;
                }
                Some(Ok((room_id, filename, result))) = self.loading.join_next(), if !self.loading.is_empty() => {
                    let (events, status) = {
                        let mut world = self.world.write().unwrap();
                        if world.room.id != Some(room_id) || world.room.filename != filename {
                            continue;
                        }
                        match result {
                            Ok(map) => (world.set_map_file(map), SessionEvent::MapLoaded),
                            Err(_) => {
                                tracing::warn!("map metadata unavailable");
                                (world.fail_map_file(), SessionEvent::MapFailed)
                            }
                        }
                    };
                    self.effects.extend(events);
                    self.publish_effects()?;
                    self.emit(status)?;
                }
            }
        }
    }

    async fn send_request(
        &mut self,
        stream: &mut TcpStream,
        request: Request,
    ) -> Result<(), DisconnectReason> {
        if request.reply.is_closed() {
            return Ok(());
        }
        let now = self.clock.now_ms();
        let lane = request.command.lane();
        let encoded = request
            .command
            .encode(&self.world.read().unwrap(), request.room, now);
        let result = match encoded {
            Ok(packet) => {
                self.write(stream, &packet).await?;
                self.outbox.sent(lane, packet);
                Ok(())
            }
            Err(e) => Err(e),
        };
        let _ = request.reply.send(result);
        Ok(())
    }

    fn enqueue(
        &mut self,
        input: DriverInput,
        bank: &mut JoinSet<BankLoad>,
    ) -> Result<(), DisconnectReason> {
        let request = match input {
            DriverInput::Injected(packet, effects) => {
                self.effects.extend(effects);
                return self.publish_packet(packet, SessionEvent::Injected);
            }
            DriverInput::Request(request) => request,
        };
        if request.reply.is_closed() {
            return Ok(());
        }
        match request.command {
            Command::LoadBank => {
                let world = self.world.read().unwrap();
                let error = if world.room.id != Some(request.room) {
                    ActionError::Superseded
                } else if !bank.is_empty() {
                    ActionError::Pending
                } else if let Some(char_id) = world.char_id {
                    let epoch = world.inventory.bank_epoch();
                    let maps = self.maps.clone();
                    let token = self.token.clone();
                    bank.spawn(async move {
                        let result =
                            auth::fetch_bank(maps.http(), maps.base_url(), char_id, &token).await;
                        BankLoad {
                            epoch,
                            result,
                            reply: request.reply,
                        }
                    });
                    return Ok(());
                } else {
                    ActionError::NotReady
                };
                let _ = request.reply.send(Err(error));
            }
            _ => self.outbox.enqueue(request),
        }
        Ok(())
    }

    fn finish_bank_load(&mut self, load: BankLoad) -> Result<(), DisconnectReason> {
        let result = match load.result {
            Ok(bank) => {
                let replaced = self
                    .world
                    .write()
                    .unwrap()
                    .inventory
                    .replace_bank(load.epoch, bank.items);
                if replaced {
                    self.effects
                        .extend(bank.malformed.into_iter().map(WorldEvent::Malformed));
                    self.publish_effects()?;
                    Ok(())
                } else {
                    Err(ActionError::Superseded)
                }
            }
            Err(error) => Err(ActionError::BankLoad(error.to_string())),
        };
        let _ = load.reply.send(result);
        Ok(())
    }

    async fn write(
        &mut self,
        stream: &mut TcpStream,
        packet: &str,
    ) -> Result<(), DisconnectReason> {
        timeout(Duration::from_secs(5), stream.write_all(packet.as_bytes()))
            .await
            .map_err(|_| DisconnectReason::ConnectionLost("write timed out".into()))??;
        for text in packet.split_terminator('\0') {
            if text.starts_with("%xt%")
                && let Ok(Message::Xt(xt)) = parse(text)
            {
                let mut args = [""; 3];
                let mut count = 0;
                for (dest, arg) in args.iter_mut().zip(xt.args()) {
                    *dest = arg;
                    count += 1;
                }
                self.world.write().unwrap().record_outgoing(
                    xt.cmd,
                    &args[..count],
                    self.clock.now_ms(),
                );
            }
            if !self.events.is_closed() {
                let visible = if let Some((head, _)) = text.split_once("<pword>") {
                    format!("{head}<pword>[redacted]</pword></login></body></msg>")
                } else {
                    text.to_owned()
                };
                self.emit(SessionEvent::Outbound(visible))?;
            }
        }
        Ok(())
    }

    fn apply(&mut self, message: &Message<'_>) {
        self.world
            .write()
            .unwrap()
            .apply_into(message, self.clock.now_ms(), &mut self.effects);
    }

    fn publish_packet(
        &mut self,
        packet: Packet,
        event: fn(Packet, Option<CellMove>) -> SessionEvent,
    ) -> Result<(), DisconnectReason> {
        // The client must announce a departure before delivering the packet's response.
        let movement = match self.effects.pop_if(|e| matches!(e, WorldEvent::Moved(_))) {
            Some(WorldEvent::Moved(movement)) => Some(movement),
            _ => None,
        };
        self.emit(event(packet, movement))?;
        self.publish_effects()
    }

    fn publish_effects(&mut self) -> Result<(), DisconnectReason> {
        let mut effects = std::mem::take(&mut self.effects);
        for event in effects.drain(..) {
            if let WorldEvent::Malformed(field) = &event {
                tracing::warn!(field, "malformed packet section");
            }
            if let WorldEvent::AreaChanged = event {
                self.loading = JoinSet::new();
                let room = &self.world.read().unwrap().room;
                if let Some(room_id) = room.id
                    && !room.filename.is_empty()
                {
                    let filename = room.filename.clone();
                    let maps = self.maps.clone();
                    self.loading.spawn(async move {
                        let path = filename.strip_prefix('/').unwrap_or(&filename);
                        let result = maps.get(path).await;
                        (room_id, filename, result)
                    });
                }
            }
            self.emit(SessionEvent::World(event))?;
        }
        self.effects = effects;
        Ok(())
    }

    fn receive(&mut self, frame: &[u8], startup: &mut Startup) -> Result<(), DisconnectReason> {
        let text = match unpack(frame) {
            Ok(text) => text,
            Err(e) => {
                tracing::warn!(frame = %wire::redacted(frame), %e);
                return Ok(());
            }
        };
        let message = match parse(&text) {
            Ok(message) => message,
            Err(e) => {
                tracing::warn!(frame = %wire::redacted(frame), %e);
                return Ok(());
            }
        };
        self.apply(&message);
        let result = self.react(&message, startup);
        let json = json_body(&text, message);
        self.publish_packet(Packet { text, json }, SessionEvent::Inbound)?;
        result
    }

    fn react(
        &mut self,
        message: &Message<'_>,
        startup: &mut Startup,
    ) -> Result<(), DisconnectReason> {
        use DisconnectReason as Reason;

        match message {
            Message::Xml(xml) => match xml.action.as_str() {
                "apiOK" => {
                    if let Some(login) = startup.login.take() {
                        self.transition(Phase::LoggingIn)?;
                        startup.packets.push(login);
                    }
                }
                "apiKO" => return Err(Reason::ApiVersionRejected),
                "joinOK" if *self.phase.borrow() == Phase::Loading => startup.joined = true,
                "logout" => return Err(Reason::LoggedOut),
                _ => {}
            },
            Message::Json { cmd, .. }
                if cmd == "loadInventoryBig"
                    && startup.joined
                    && *self.phase.borrow() == Phase::Loading =>
            {
                let ready = {
                    let w = self.world.read().unwrap();
                    w.room.id.is_some() && w.inventory.loaded
                };
                if ready {
                    self.transition(Phase::Ready)?;
                }
            }
            _ => {}
        }
        for event in &self.effects {
            match event {
                WorldEvent::LoginFailed(reason) => {
                    let detail = match message {
                        Message::Xt(xt) => xt.arg(3),
                        Message::Xml(xml) => xml.error.as_deref(),
                        _ => None,
                    }
                    .unwrap_or("login refused");
                    return Err(match reason {
                        LoginFailure::GameVersion(version) => {
                            Reason::VersionRejected(version.clone())
                        }
                        LoginFailure::TemporaryLockout => Reason::LockedOut(detail.into()),
                        LoginFailure::MultiLogin => Reason::LoggedInElsewhere,
                        LoginFailure::Rejected => Reason::Rejected(detail.into()),
                    });
                }
                WorldEvent::LogoutWarning(secs) => return Err(Reason::Kicked { secs: *secs }),
                WorldEvent::LoggedIn if *self.phase.borrow() == Phase::LoggingIn => {
                    self.transition(Phase::Loading)?;
                    startup.packets.push(encode::first_join().into());
                    startup.packets.push(encode::clear_ignore_list().into());
                }
                WorldEvent::AreaChanged if startup.joined => {
                    let world = self.world.read().unwrap();
                    let (Some(room), Some(uid), Some(me)) = (world.room.id, world.uid, world.me())
                    else {
                        return Err(Reason::Protocol("missing room or player".into()));
                    };
                    startup.packets.push(
                        encode::move_to_cell(room, &me.cell, &me.pad)
                            .map_err(|e| Reason::Protocol(e.to_string()))?,
                    );
                    if !world.inventory.loaded {
                        startup.packets.push(encode::retrieve_user_data(room, uid));
                        startup.packets.push(encode::retrieve_inventory(room, uid));
                    }
                    let mut missing: Vec<_> = world
                        .room
                        .players
                        .values()
                        .filter(|player| player.class.is_empty())
                        .filter_map(|player| player.uid)
                        .filter(|&other| other != uid)
                        .collect();
                    drop(world);
                    missing.sort_unstable();
                    missing.dedup();
                    for users in missing.chunks(USER_DATA_BATCH_SIZE) {
                        startup.packets.push(
                            encode::retrieve_user_datas(room, users)
                                .map_err(|e| Reason::Protocol(e.to_string()))?,
                        );
                    }
                }
                WorldEvent::Server(text) | WorldEvent::Warning(text) | WorldEvent::Notify(text)
                    if is_slowdown(text) =>
                {
                    self.outbox.slow_down();
                }
                _ => {}
            }
        }
        Ok(())
    }
}

struct Startup {
    login: Option<String>,
    joined: bool,
    packets: Vec<String>,
}
