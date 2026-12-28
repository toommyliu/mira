use std::time::Duration;

use mira_protocol::EquipmentSlot;
pub(crate) use mira_protocol::model::inventory::Boost;
pub(crate) use mira_protocol::model::world::{Faction, Identity};
use mira_protocol::packet::world::ServerLine;
pub(crate) use mira_protocol::packet::world::{GoldExpPacket, MoveToAreaPacket, WearLoadoutPacket};
use mira_protocol::state::world::transfer_target;
use serde::Deserialize;
use tokio::time::{Instant, sleep, timeout_at};

use super::{
    POLL, Readiness, State, WarningLine,
    arguments::Name,
    arrive, bank, combat,
    events::{LoaderIdentity, own_change, updates_players},
    inventory::{self, ItemQuery, Row},
    players, poll, quests,
    rooms::{self, Rooms},
    same_name,
    wait::{self, Waited},
    wait_for_action, wait_until_ready, world,
};
use crate::bridge::{
    self, BridgeError, Event, GameAction, Interruption, Loader, Packets, Subscription, Value,
    packets::{disconnected, wire},
};

const JOIN_TIMEOUT: Duration = Duration::from_secs(20);
const JUMP_TIMEOUT: Duration = Duration::from_secs(5);
const WALK_STALL_TIMEOUT: Duration = Duration::from_secs(3);
const REST_TIMEOUT: Duration = Duration::from_secs(10);
const RESPAWN_TIMEOUT: Duration = Duration::from_secs(12);
const OUTFIT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_CELL: &str = "Enter";
const DEFAULT_PAD: &str = "Spawn";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(crate) enum FactionQuery {
    Name(Name),
    FactionId {
        #[serde(rename = "factionId")]
        faction_id: i32,
    },
}

impl FactionQuery {
    pub(crate) fn selector(self) -> Value {
        match self {
            Self::Name(name) => Value::String(name.key()),
            Self::FactionId { faction_id } => Value::Number(f64::from(faction_id)),
        }
    }
}

pub(crate) fn state(loader: &impl Loader) -> Result<Option<State>, BridgeError> {
    Ok(match bridge::player::get_avatar_state(loader)? {
        Value::Number(state) => wire::whole(state).and_then(State::from_game),
        _ => None,
    })
}

pub(crate) async fn wait_for_combat_exit(
    loader: &impl Loader,
    subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription,
    timeout: Option<Duration>,
) -> Result<bool, BridgeError> {
    let waited = wait::until(
        subscribe(updates_players),
        timeout,
        wait::RECHECK,
        |event| {
            matches!(
                own_change(
                    event,
                    &LoaderIdentity(loader),
                    players::Vitals::combat_state
                ),
                Some(State::Idle | State::Dead)
            )
        },
        || Ok((state(loader)? != Some(State::Combat)).then_some(())),
    )
    .await?;
    Ok(waited != Waited::TimedOut)
}

pub(crate) fn position(loader: &impl Loader) -> Result<Option<(f64, f64)>, BridgeError> {
    Ok(match bridge::player::get_position(loader)? {
        Value::List(point) => match point.as_slice() {
            [Value::Number(x), Value::Number(y)] if x.is_finite() && y.is_finite() => {
                Some((*x, *y))
            }
            _ => None,
        },
        _ => None,
    })
}

pub(crate) fn has_boost(loader: &impl Loader, boost: Boost) -> Result<bool, BridgeError> {
    let kind = match boost {
        Boost::Gold => "gold",
        Boost::Xp => "xp",
        Boost::Rep => "rep",
        Boost::ClassPoints => "class",
    };
    bridge::player::has_active_boost(loader, kind)
}

fn faction_from(value: Value) -> Option<Faction> {
    let Value::Object(mut row) = value else {
        return None;
    };
    let Value::String(name) = row.remove("sName")? else {
        return None;
    };
    let integer = |key: &str| match row.get(key) {
        Some(Value::Number(n)) => wire::whole(*n),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    Some(Faction {
        faction_id: integer("FactionID").unwrap_or_default(),
        name,
        rank: integer("iRank").unwrap_or_default(),
        rep: integer("iRep").unwrap_or_default(),
    })
}

#[expect(clippy::disallowed_methods, reason = "lists all factions")]
pub(crate) fn factions(loader: &impl Loader) -> Result<Vec<Faction>, BridgeError> {
    Ok(inventory::rows(
        bridge::player::get_factions(loader)?,
        faction_from,
    ))
}

pub(crate) fn faction(
    loader: &impl Loader,
    query: FactionQuery,
) -> Result<Option<Faction>, BridgeError> {
    Ok(faction_from(bridge::player::get_faction(
        loader,
        query.selector(),
    )?))
}

pub(crate) fn identity(loader: &impl Loader) -> Result<Option<Identity>, BridgeError> {
    Ok(identity_of(&bridge::player::get_data(loader)?))
}

pub(super) fn identity_of(data: &Value) -> Option<Identity> {
    let Value::Object(data) = data else {
        return None;
    };
    let Some(Value::String(name)) = data.get("strUsername") else {
        return None;
    };
    let guild = match data.get("guild") {
        Some(Value::Object(guild)) => match guild.get("Name") {
            Some(Value::String(guild)) if !guild.is_empty() => Some(guild.clone()),
            _ => None,
        },
        _ => None,
    };
    let level = match data.get("intLevel") {
        Some(Value::Number(level)) if *level >= 1.0 => Some(*level as u32),
        Some(Value::String(level)) => level.parse().ok(),
        _ => None,
    };
    let class = match data.get("strClassName") {
        Some(Value::String(class)) if !class.trim().is_empty() => Some(class.trim().to_owned()),
        _ => None,
    };
    Some(Identity {
        name: name.clone(),
        guild,
        level,
        class,
    })
}

pub(crate) fn outfit_names(loader: &impl Loader) -> Result<Vec<String>, BridgeError> {
    #[expect(clippy::disallowed_methods, reason = "collects every outfit name")]
    Ok(inventory::texts(bridge::outfits::get_names(loader)?))
}

pub(super) async fn can_travel(loader: &impl Loader) -> Result<bool, BridgeError> {
    // A new transfer can recover from a failed download, even when local jumps cannot.
    Ok(loader.failed_map() || wait_until_ready(loader).await?)
}

pub(crate) async fn join(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    map: &str,
    rooms: Rooms,
    cell: Option<&str>,
    pad: Option<&str>,
) -> Result<bool, BridgeError> {
    if map.trim().is_empty() || !can_travel(loader).await? {
        return Ok(false);
    }
    if let Some(area) = rooms::destination(loader, map, rooms)? {
        return transfer(loader, subscribe, &area, cell, pad).await;
    }
    if let Some(cell) = cell {
        return jump(loader, cell, pad, true).await;
    }
    let Some(here) = bridge::player::get_cell(loader)? else {
        return Ok(false);
    };
    if pad.is_some() {
        return jump(loader, &here, pad, true).await;
    }
    wait_for_cell(loader, &here, None).await
}

async fn wait_for_cell(
    loader: &impl Loader,
    cell: &str,
    pad: Option<&str>,
) -> Result<bool, BridgeError> {
    arrive(loader, JUMP_TIMEOUT, |_| {
        Ok(bridge::world::is_cell_ready(loader, cell, pad)?.then_some(true))
    })
    .await
}

pub(super) async fn transfer(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    map: &str,
    cell: Option<&str>,
    pad: Option<&str>,
) -> Result<bool, BridgeError> {
    let (name, room) = transfer_target(map);
    let requested_cell = cell.unwrap_or(DEFAULT_CELL);
    let requested_pad = pad.unwrap_or(DEFAULT_PAD);
    let _moving = loader.moves().begin();
    if !ready_to_transfer(loader, subscribe).await? {
        return Ok(false);
    }
    let deadline = Instant::now() + JOIN_TIMEOUT;
    let moves = subscribe(Packets::<MoveToAreaPacket>::wants);
    let warnings = Packets::<WarningLine>::subscribe(subscribe);
    let before = loader.moves().departed();
    #[expect(clippy::disallowed_methods, reason = "waits for the landing itself")]
    bridge::player::join_map(loader, map, Some(requested_cell), Some(requested_pad))?;
    let sent = loader.moves().departed_since(before);
    let moved = tokio::select! {
        moved = timeout_at(deadline, transfer_reply(&moves, name, room)) => matches!(moved, Ok(true)),
        Some(()) = warnings.answer(JOIN_TIMEOUT, |warning| {
            join_refused(name, &warning.message).then_some(())
        }) => false,
    };
    if !moved {
        return Ok(false);
    }
    let mut needs_jump = false;
    let landed = arrive(loader, deadline - Instant::now(), |readiness| {
        let loaded = readiness >= Readiness::InWorld
            && bridge::player::get_map(loader)?.is_some_and(|here| here.eq_ignore_ascii_case(name))
            && (room.is_none() || world::room_number(loader)? == room);
        if !loaded {
            return Ok(None);
        }
        let Some(here) = bridge::player::get_cell(loader)? else {
            return Ok(None);
        };
        if cell.is_some() || pad.is_some() {
            let cells = world::cells(loader)?;
            let Some(known) = known_cell(&cells, requested_cell, true) else {
                return Ok(Some(false));
            };
            needs_jump = here != known
                || pad.is_some()
                    && bridge::player::get_pad(loader)?.as_deref() != Some(requested_pad);
        }
        Ok(
            (readiness == Readiness::Ready && bridge::world::is_cell_ready(loader, &here, None)?)
                .then_some(true),
        )
    })
    .await?;
    if !landed {
        return Ok(false);
    }
    loader.moves().land_sent(sent);
    if needs_jump || (pad.is_some() && !pad_exists(loader, requested_pad)?) {
        return jump(loader, requested_cell, pad, true).await;
    }
    Ok(true)
}

async fn transfer_reply(moves: &Subscription, name: &str, room: Option<u32>) -> bool {
    loop {
        let Ok(event) = moves.next().await else {
            // After lag, the loaded map and room still have to match.
            return true;
        };
        let Event::ExtensionResponse { packet } = event else {
            return false;
        };
        if !packet
            .read::<MoveToAreaPacket>()
            .is_some_and(|moved| moved.map.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if let Some(room) = room
            && let Some(area) = packet.body().and_then(|body| body["areaName"].as_str())
            && transfer_target(area).1 != Some(room)
        {
            continue;
        }
        return true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrival {
    Arrived,
    Refused(Refusal),
    Missed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    LockedZone,
    RoomFull,
    IgnoringGoto,
}

fn join_refused(name: &str, message: &str) -> bool {
    let Some((zone, reason)) = message
        .strip_prefix('"')
        .and_then(|line| line.split_once('"'))
    else {
        return refused(message) == Some(Refusal::RoomFull);
    };
    zone.eq_ignore_ascii_case(name)
        && (reason.eq_ignore_ascii_case(" is not available.")
            || reason
                .strip_prefix(" map is locked until event begins.")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')))
}

fn refused(message: &str) -> Option<Refusal> {
    let message = message.to_lowercase();
    if message.contains("a locked zone.") || message.contains("is not available.") {
        Some(Refusal::LockedZone)
    } else if message.contains("is full") {
        Some(Refusal::RoomFull)
    } else if message.contains("ignoring goto") {
        Some(Refusal::IgnoringGoto)
    } else {
        None
    }
}

pub(crate) async fn go_to(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    username: &str,
) -> Result<Arrival, BridgeError> {
    let username = username.trim();
    if username.is_empty() || !can_travel(loader).await? {
        return Ok(Arrival::Missed);
    }
    let _moving = loader.moves().begin();
    if !ready_to_transfer(loader, subscribe).await? {
        return Ok(Arrival::Missed);
    }
    let deadline = Instant::now() + JOIN_TIMEOUT;
    let moves = Packets::<MoveToAreaPacket>::subscribe(subscribe);
    let warnings = Packets::<WarningLine>::subscribe(subscribe);
    let notices = Packets::<ServerLine>::subscribe(subscribe);
    let before = loader.moves().departed();
    #[expect(clippy::disallowed_methods, reason = "waits for the landing itself")]
    let local = bridge::player::go_to_player(loader, username)?;
    let sent = loader.moves().departed_since(before);
    if let Some(cell) = local {
        let arrived = wait_for_cell(loader, &cell, None).await?;
        loader.moves().land_sent(sent);
        return Ok(if arrived {
            Arrival::Arrived
        } else {
            Arrival::Missed
        });
    }
    let moved = tokio::select! {
        moved = timeout_at(deadline, moves.next()) => matches!(moved, Ok(Ok(_) | Err(Interruption::Lagged))),
        answer = answer(&warnings, &notices) => return Ok(answer),
    };
    if !moved {
        return Ok(Arrival::Missed);
    }
    let landed = arrive(loader, deadline - Instant::now(), |readiness| {
        if readiness != Readiness::Ready {
            return Ok(None);
        }
        let (Some(_), Some(cell)) = (
            players::get(loader, username)?,
            bridge::player::get_cell(loader)?,
        ) else {
            return Ok(None);
        };
        Ok(bridge::world::is_cell_ready(loader, &cell, None)?.then_some(true))
    })
    .await?;
    if !landed {
        return Ok(Arrival::Missed);
    }
    loader.moves().land_sent(sent);
    let Some(target) = players::get(loader, username)? else {
        return Ok(Arrival::Missed);
    };
    let here = bridge::player::get_cell(loader)?.unwrap_or_default();
    if target.cell.eq_ignore_ascii_case(&here) {
        return Ok(Arrival::Arrived);
    }
    let pad = (!target.pad.is_empty()).then_some(target.pad.as_str());
    Ok(if jump(loader, &target.cell, pad, true).await? {
        Arrival::Arrived
    } else {
        Arrival::Missed
    })
}

async fn answer(warnings: &Packets<WarningLine>, notices: &Packets<ServerLine>) -> Arrival {
    loop {
        let message = tokio::select! {
            Ok(warning) = warnings.next() => warning.message.clone(),
            Ok(notice) = notices.next() => notice.message.clone(),
            else => std::future::pending().await,
        };
        if let Some(answer) = answered(&message) {
            return answer;
        }
    }
}

fn answered(message: &str) -> Option<Arrival> {
    refused(message).map(Arrival::Refused).or_else(|| {
        message
            .to_lowercase()
            .contains("could not be found")
            .then_some(Arrival::Missed)
    })
}

struct LandsOnDrop<'a>(&'a bridge::Moves);

impl Drop for LandsOnDrop<'_> {
    fn drop(&mut self) {
        self.0.land_all();
    }
}

pub(crate) async fn land_moves<L: Loader + Clone + 'static>(
    loader: L,
    subscribe: impl FnOnce(Box<dyn Fn(&Event) -> bool>) -> Subscription,
) {
    let _landed = LandsOnDrop(loader.moves());
    let gate = loader.clone();
    let events = subscribe(Box::new(move |event| departs(gate.moves(), event)));
    let moves = loader.moves();
    let mut seen = moves.departed();
    let mut flying = None;
    let mut behind = None;
    loop {
        let next = match &flying {
            Some((sent, departure)) => tokio::select! {
                biased;
                next = next_move(&events, Some(departure)) => next,
                () = landed(&loader, departure, *sent) => Next::Ended,
            },
            None => next_move(&events, None).await,
        };
        flying = match next {
            Next::Departed(departure) => {
                behind = match (&departure, flying.take()) {
                    (world::Departure::Map(_), Some(cell @ (_, world::Departure::Cell { .. }))) => {
                        Some(cell)
                    }
                    (world::Departure::Map(_), _) => behind,
                    (world::Departure::Cell { .. }, _) => None,
                };
                seen += 1;
                Some((seen, departure))
            }
            Next::Refused => behind.take().filter(|(sent, _)| moves.pending(*sent)),
            Next::Ended => {
                behind = None;
                None
            }
            Next::Lagged => {
                events.clear();
                seen = moves.departed();
                behind = None;
                None
            }
        };
        if flying.is_none() {
            moves.land(seen);
        }
    }
}

// Runs inside the game's send, where no task can run. Raising the gate from the task instead
// would let a fight fire first.
fn departs(moves: &bridge::Moves, event: &Event) -> bool {
    match event {
        Event::SmartFoxDebug { .. } => {
            let departs = world::departure::<&str>(event).is_some();
            if departs {
                moves.depart();
            }
            departs
        }
        Event::ExtensionResponse { packet } => {
            (packet.is::<WarningLine>() || packet.is::<ServerLine>()) && moves.departing()
        }
        event => disconnected(event) && moves.departing(),
    }
}

enum Next {
    Departed(world::Departure),
    Refused,
    Ended,
    Lagged,
}

async fn next_move(events: &Subscription, flying: Option<&world::Departure>) -> Next {
    loop {
        let Ok(event) = events.next().await else {
            return Next::Lagged;
        };
        if let Some(later) = world::departure(&event) {
            return Next::Departed(later);
        }
        let Event::ExtensionResponse { packet } = event else {
            return Next::Ended;
        };
        let Some(world::Departure::Map(destination)) = flying else {
            continue;
        };
        let refused = if let Some(warning) = packet.read::<WarningLine>() {
            match destination {
                Some(name) => join_refused(name, &warning.message),
                None => answered(&warning.message).is_some(),
            }
        } else {
            packet
                .read::<ServerLine>()
                .is_some_and(|notice| answered(&notice.message).is_some())
        };
        if refused {
            return Next::Refused;
        }
    }
}

async fn landed(loader: &impl Loader, flying: &world::Departure, departure: u64) {
    let moves = loader.moves();
    moves.unguarded().await;
    match flying {
        world::Departure::Cell { cell, .. } => {
            let ready = poll(POLL, JUMP_TIMEOUT, || {
                if !moves.pending(departure) {
                    return Ok(Some(()));
                }
                if moves.guarded() {
                    return Ok(None);
                }
                Ok(bridge::world::is_cell_ready(loader, cell, None)?.then_some(()))
            });
            if let Err(error) = ready.await {
                tracing::debug!(%error, cell, "couldn't read whether the cell is ready");
            }
        }
        world::Departure::Map(_) => {
            if moves.pending(departure) {
                sleep(JOIN_TIMEOUT).await;
            }
        }
    }
}

pub(crate) async fn respawned(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
) -> Result<bool, BridgeError> {
    let revived = wait::until(
        subscribe(updates_players),
        Some(RESPAWN_TIMEOUT),
        wait::RECHECK,
        |event| {
            own_change(event, &LoaderIdentity(loader), |v| {
                v.may_revive().then_some(())
            })
            .is_some()
        },
        || Ok(bridge::player::is_alive(loader)?.then_some(())),
    )
    .await?;
    Ok(revived == Waited::Ready(()))
}

pub(super) async fn ready_to_transfer(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
) -> Result<bool, BridgeError> {
    Ok(respawned(loader, subscribe).await?
        && combat::exit(loader, subscribe).await?
        && wait_for_action(loader, GameAction::Tfer).await?)
}

pub(crate) async fn jump(
    loader: &impl Loader,
    cell: &str,
    pad: Option<&str>,
    auto_correct: bool,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let cells = world::cells(loader)?;
    let Some(cell) = known_cell(&cells, cell, auto_correct) else {
        return Ok(false);
    };
    move_and_correct(loader, cell, pad, auto_correct, false).await
}

/// Skua moves to cells the map doesn't list too. The game reaches labels in other scenes, which
/// `world.getCells` leaves out, and records any other cell as the player's own.
pub(crate) async fn jump_to_cell(
    loader: &impl Loader,
    cell: &str,
    pad: Option<&str>,
    auto_correct: bool,
    client_only: bool,
) -> Result<bool, BridgeError> {
    if cell.trim().is_empty() || !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let cells = if auto_correct {
        world::cells(loader)?
    } else {
        Vec::new()
    };
    let cell = known_cell(&cells, cell, true).unwrap_or(cell);
    move_and_correct(loader, cell, pad, auto_correct, client_only).await
}

async fn move_and_correct(
    loader: &impl Loader,
    cell: &str,
    pad: Option<&str>,
    auto_correct: bool,
    client_only: bool,
) -> Result<bool, BridgeError> {
    let pad = pad.unwrap_or(DEFAULT_PAD);
    let _moving = loader.moves().begin();
    if !move_to(loader, cell, pad, client_only).await? {
        return Ok(false);
    }
    if !auto_correct || pad_exists(loader, pad)? {
        return Ok(true);
    }
    match corrected_pad(pad, &world::cell_pads(loader)?) {
        Some(pad) => move_to(loader, cell, pad, client_only).await,
        None => Ok(true),
    }
}

fn pad_exists(loader: &impl Loader, pad: &str) -> Result<bool, BridgeError> {
    Ok(pad.eq_ignore_ascii_case("none")
        || !bridge::flash::is_null(loader, &format!("{}{pad}", bridge::paths::MAP_OBJECT))?)
}

fn known_cell<'a>(cells: &'a [String], cell: &str, ignore_case: bool) -> Option<&'a str> {
    cells
        .iter()
        .find(|known| *known == cell)
        .or_else(|| {
            ignore_case
                .then(|| cells.iter().find(|known| same_name(known, cell)))
                .flatten()
        })
        .map(String::as_str)
}

fn corrected_pad<'a>(pad: &str, pads: &'a [String]) -> Option<&'a str> {
    let named = |name: &str| {
        pads.iter()
            .map(String::as_str)
            .find(|known| same_name(known, name))
    };
    named(pad).or_else(|| std::iter::once("Left").chain(world::PADS).find_map(named))
}

async fn move_to(
    loader: &impl Loader,
    cell: &str,
    pad: &str,
    client_only: bool,
) -> Result<bool, BridgeError> {
    let before = loader.moves().departed();
    #[expect(clippy::disallowed_methods, reason = "waits for the landing itself")]
    if client_only {
        bridge::skua::jump_correct_room(loader, cell, pad, Some(false), Some(true))?;
    } else {
        bridge::player::jump(loader, cell, Some(pad))?;
    }
    let sent = loader.moves().departed_since(before);
    let arrived = wait_for_cell(loader, cell, Some(pad)).await?;
    // The packet watcher would otherwise start a second landing timeout after this guard drops.
    loader.moves().land_sent(sent);
    if !arrived && tracing::enabled!(tracing::Level::DEBUG) {
        tracing::debug!(cell, pad, state = %world::cell_state(loader), "the cell never became ready");
    }
    Ok(arrived)
}

pub(super) fn split_room(area: &str) -> (&str, Option<&str>) {
    let (map, _) = transfer_target(area);
    (map, area[map.len()..].strip_prefix('-'))
}

pub(crate) fn walk_to(loader: &impl Loader, x: i32, y: i32) -> Result<bool, BridgeError> {
    if bridge::player::get_hp(loader)? <= 0 {
        return Ok(false);
    }
    bridge::player::walk_to(loader, x, y, None)
}

pub(crate) async fn walk_and_arrive(
    loader: &impl Loader,
    x: i32,
    y: i32,
    speed: Option<f64>,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await?
        || bridge::player::get_hp(loader)? <= 0
        || !bridge::player::walk_to(loader, x, y, speed)?
    {
        return Ok(false);
    }
    let mut closest = f64::INFINITY;
    let mut last_progress = Instant::now();
    loop {
        if let Some((at_x, at_y)) = position(loader)? {
            let dx = at_x - f64::from(x);
            let dy = at_y - f64::from(y);
            if dx.abs() < 1.0 && dy.abs() < 1.0 {
                return Ok(true);
            }
            let distance = dx.hypot(dy);
            if distance < closest {
                closest = distance;
                last_progress = Instant::now();
            }
        }
        if last_progress.elapsed() >= WALK_STALL_TIMEOUT {
            return Ok(false);
        }
        sleep(POLL).await;
    }
}

pub(crate) async fn rest(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    until_full: bool,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let recovery = || -> Result<Option<bool>, BridgeError> {
        Ok(match bridge::player::is_fully_rested(loader)? {
            Value::Bool(false) => None,
            Value::Bool(true) => Some(true),
            _ => Some(false),
        })
    };
    if until_full && let Some(result) = recovery()? {
        return Ok(result);
    }
    if !wait_for_action(loader, GameAction::Rest).await? {
        return Ok(false);
    }
    let changes = until_full.then(|| subscribe(updates_players));
    if !bridge::player::rest(loader)? {
        return Ok(false);
    }
    let Some(changes) = changes else {
        return Ok(true);
    };
    let rested = wait::until(
        changes,
        Some(REST_TIMEOUT),
        wait::RECHECK,
        |event| {
            own_change(event, &LoaderIdentity(loader), |v| {
                v.recovery().then_some(())
            })
            .is_some()
        },
        recovery,
    )
    .await?;
    Ok(rested == Waited::Ready(true))
}

pub(crate) async fn equip_outfit(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    name: &str,
    keep_colors: Option<bool>,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let Value::Object(outfit) = bridge::outfits::get(loader, name)? else {
        return Ok(false);
    };
    let outfit = Row(outfit);
    let items: Vec<i32> = EquipmentSlot::OUTFIT
        .iter()
        .filter_map(|slot| outfit.positive(slot.0))
        .collect();
    for id in &items {
        let item = ItemQuery::ItemId { item_id: *id };
        if !bridge::inventory::has_item(loader, item.selector())?
            && !bank::withdraw(loader, &subscribe, &item).await?
        {
            return Ok(false);
        }
    }
    if !wait_for_action(loader, GameAction::EquipLoadout).await? {
        return Ok(false);
    }
    let changes = subscribe(Packets::<inventory::EquipItemPacket>::wants);
    if !bridge::outfits::equip(loader, name, keep_colors)? {
        return Ok(false);
    }
    let ids = quests::id_list(&items);
    let equipped = wait::until(
        changes,
        Some(OUTFIT_TIMEOUT),
        wait::RECHECK,
        |_| true,
        || Ok(bridge::outfits::is_equipped(loader, ids.clone())?.then_some(())),
    )
    .await?;
    if equipped != Waited::Ready(()) {
        return Ok(false);
    }
    wear_outfit(loader, Packets::subscribe(&subscribe), name, keep_colors).await
}

pub(crate) async fn wear_outfit(
    loader: &impl Loader,
    replies: Packets<WearLoadoutPacket>,
    name: &str,
    keep_colors: Option<bool>,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? || !wait_for_action(loader, GameAction::WearLoadout).await?
    {
        return Ok(false);
    }
    replies.clear();
    if !bridge::outfits::wear(loader, name, keep_colors)? {
        return Ok(false);
    }
    let uid = i64::from(bridge::player::get_user_id(loader)?);
    Ok(replies
        .answer(OUTFIT_TIMEOUT, |packet| {
            (packet.uid == uid).then_some(packet.success)
        })
        .await
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use super::Rooms::Public;
    use super::*;
    use crate::bridge::{Event, Events, Value, from_json};
    use crate::domain::testing::{FakeLoader, debug_logs, packet, readiness, text};
    use crate::session::tests::{as3_fixture, fixture};

    fn player(hp: i32) -> (FakeLoader, Rc<RefCell<Vec<(f64, f64)>>>) {
        let walks = Rc::new(RefCell::new(Vec::new()));
        let seen = walks.clone();
        let loader = FakeLoader::new(move |callback, args| {
            Ok(match (callback, args) {
                ("player.getHp", _) => Value::Number(f64::from(hp)),
                ("player.walkTo", [Value::Number(x), Value::Number(y), _]) => {
                    seen.borrow_mut().push((*x, *y));
                    Value::Bool(true)
                }
                (other, _) => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, walks)
    }

    #[test]
    fn a_dead_player_does_not_walk() {
        let (dead, walks) = player(0);
        assert_eq!(walk_to(&dead, 10, 20), Ok(false));
        assert!(walks.borrow().is_empty());
        let (alive, walks) = player(500);
        assert_eq!(walk_to(&alive, 10, 20), Ok(true));
        assert_eq!(*walks.borrow(), [(10.0, 20.0)]);
    }

    struct Place {
        logged_in: bool,
        map: String,
        room: u32,
        cell: String,
        pad: String,
        loading: u32,
        cell_busy: bool,
        art: u32,
        transfer_lock: u32,
        joins: Vec<Vec<Value>>,
        jumps: Vec<Vec<Value>>,
        gotos: Vec<Value>,
        friend: Option<(&'static str, &'static str)>,
        state: State,
    }

    fn in_map(map: &str, cell: &str) -> Place {
        Place {
            logged_in: true,
            map: map.into(),
            room: 1,
            cell: cell.into(),
            pad: "Spawn".into(),
            loading: 0,
            cell_busy: false,
            art: 0,
            transfer_lock: 0,
            joins: Vec::new(),
            jumps: Vec::new(),
            gotos: Vec::new(),
            friend: None,
            state: State::Idle,
        }
    }

    fn children(cell: &str) -> Vec<&'static str> {
        match cell {
            "Enter" => vec!["Right", "Spawn"],
            "r2" => vec!["Spawn", "Left"],
            _ => vec!["Right", "Left", "spawn", "Forge"],
        }
    }

    fn traveller(place: Place) -> (FakeLoader, Rc<RefCell<Place>>) {
        let place = Rc::new(RefCell::new(place));
        let state = place.clone();
        let loader = FakeLoader::new(move |callback, args| {
            let mut place = state.borrow_mut();
            Ok(match callback {
                "auth.isLoggedIn" | "player.hasAvatar" => Value::Bool(place.logged_in),
                "player.getReadiness" if !place.logged_in => readiness(false, false, false),
                "player.getReadiness" => {
                    let world_loaded = place.loading == 0;
                    place.loading = place.loading.saturating_sub(1);
                    let avatar_loaded = world_loaded && place.art == 0;
                    if world_loaded {
                        place.art = place.art.saturating_sub(1);
                    }
                    readiness(true, world_loaded, avatar_loaded)
                }
                "player.getMap" => Value::String(place.map.clone()),
                "world.getAreaName" => Value::String(format!("{}-{}", place.map, place.room)),
                "world.getCells" => Value::List(
                    ["Enter", "r2", "r4", "Room"]
                        .map(|cell| Value::String(cell.into()))
                        .to_vec(),
                ),
                "world.getCellPads" => Value::List(
                    children(&place.cell)
                        .into_iter()
                        .filter(|child| {
                            world::PADS
                                .iter()
                                .any(|pad| pad.eq_ignore_ascii_case(child))
                        })
                        .map(|pad| Value::String(pad.into()))
                        .collect(),
                ),
                "world.isActionAvailable" if args == [Value::String("tfer".into())] => {
                    let available = place.transfer_lock == 0;
                    place.transfer_lock = place.transfer_lock.saturating_sub(1);
                    Value::Bool(available)
                }
                "player.joinMap" => {
                    if place.transfer_lock == 0 && place.state == State::Idle {
                        place.joins.push(args.to_vec());
                    }
                    Value::Undefined
                }
                "player.jump" => {
                    place.jumps.push(args.to_vec());
                    place.cell = text(&args[0]);
                    place.pad = text(&args[1]);
                    if place.state == State::Combat {
                        place.state = State::Idle;
                    }
                    Value::Undefined
                }
                "player.goToPlayer" => {
                    if place.state == State::Idle {
                        place.gotos.push(args[0].clone());
                        if let Some((map, cell)) = place.friend {
                            place.cell = cell.into();
                            if place.map == map {
                                return Ok(Value::String(cell.into()));
                            }
                            place.map = map.into();
                            place.loading = 3;
                        }
                    }
                    Value::Undefined
                }
                "player.getAvatarState" => Value::Number(match place.state {
                    State::Dead => 0.0,
                    State::Idle => 1.0,
                    State::Combat => 2.0,
                }),
                "player.isAlive" => Value::Bool(place.logged_in && place.state != State::Dead),
                "flash.isNull" => match text(&args[0]).strip_prefix("world.map.") {
                    Some(child) => Value::Bool(!children(&place.cell).contains(&child)),
                    None => Value::Bool(false),
                },
                "world.getMonsters" => Value::List(Vec::new()),
                "combat.cancelAutoAttack" | "combat.cancelTarget" => Value::Null,
                "player.getPad" => Value::String(place.pad.clone()),
                "player.getCell" => Value::String(place.cell.clone()),
                "players.get" => match place.friend {
                    Some((map, cell))
                        if args == [Value::String("player2".into())] && place.map == map =>
                    {
                        Value::Object(
                            [
                                ("username", Value::String("player2".into())),
                                ("userId", Value::Number(2.0)),
                                ("cell", Value::String(cell.into())),
                            ]
                            .into_iter()
                            .map(|(key, value)| (key.to_owned(), value))
                            .collect(),
                        )
                    }
                    _ => Value::Null,
                },
                "world.isCellReady" => Value::Bool(
                    place.loading == 0
                        && !place.cell_busy
                        && place.cell.eq_ignore_ascii_case(&text(&args[0]))
                        && (args[1] == Value::Null || place.pad == text(&args[1])),
                ),
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, place)
    }

    fn move_to_area(place: &RefCell<Place>, events: &Events, id: i32, area: &str, cell: &str) {
        let (map, room) = area.rsplit_once('-').unwrap();
        {
            let mut place = place.borrow_mut();
            place.map = map.into();
            place.room = room.parse().unwrap();
            place.cell = cell.into();
            place.pad = "Spawn".into();
        }
        events.publish(&packet(serde_json::json!({
            "cmd":"moveToArea", "areaId":id, "areaName":area, "intType":0,
            "uoBranch":[{"entID":7,"strFrame":cell,"strPad":"Spawn"}]
        })));
    }

    async fn transfer_later(
        place: &RefCell<Place>,
        events: &Events,
        area: &str,
        cell: &str,
        art: u32,
    ) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        place.borrow_mut().loading = 3;
        place.borrow_mut().art = art;
        move_to_area(place, events, 43, area, cell);
    }

    #[tokio::test(start_paused = true)]
    async fn a_blank_map_never_interrupts_a_fight() {
        let (loader, _) = traveller(Place {
            state: State::Combat,
            ..in_map("battleon", "Enter")
        });
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            join(
                &loader,
                &subscribe,
                "  ",
                Rooms::default(),
                Some("Room"),
                None
            )
            .await,
            Ok(false)
        );
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn joining_finishes_once_the_server_moves_the_player_and_the_map_loads() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let (joined, ()) = tokio::join!(
            join(
                &loader,
                &subscribe,
                "yulgar-1234",
                Public,
                Some("Room"),
                None
            ),
            transfer_later(&place, &events, "yulgar-1234", "Room", 0),
        );
        assert_eq!(joined, Ok(true));
        {
            let place = place.borrow();
            assert_eq!(place.loading, 0);
            assert_eq!(
                place.joins,
                [vec!["yulgar-1234".into(), "Room".into(), "Spawn".into()]]
            );
        }

        let (loader, place) = traveller(Place {
            transfer_lock: 5,
            ..in_map("battleon", "Enter")
        });
        let (joined, ()) = tokio::join!(
            join(&loader, &subscribe, "yulgar-1234", Public, None, None),
            transfer_later(&place, &events, "yulgar-1234", "Enter", 0),
        );
        assert_eq!(joined, Ok(true));
        assert_eq!(place.borrow().joins.len(), 1);

        for state in [State::Dead, State::Combat] {
            let (loader, place) = traveller(Place {
                state,
                ..in_map("battleon", "Enter")
            });
            let (joined, (), ()) = tokio::join!(
                join(&loader, &subscribe, "yulgar-1234", Public, None, None),
                async {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    if place.borrow().state == State::Dead {
                        place.borrow_mut().state = State::Idle;
                    }
                },
                async {
                    let sent = poll(POLL, JOIN_TIMEOUT, || {
                        Ok((!place.borrow().joins.is_empty()).then_some(()))
                    })
                    .await
                    .unwrap();
                    if sent.is_some() {
                        transfer_later(&place, &events, "yulgar-1234", "Enter", 0).await;
                    }
                },
            );
            assert_eq!(joined, Ok(true), "{state:?}");
            assert_eq!(place.borrow().joins.len(), 1);
        }
    }

    async fn answered_go_to(
        loader: &FakeLoader,
        place: &RefCell<Place>,
        username: &str,
    ) -> Result<Arrival, BridgeError> {
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let answer = async {
            poll(POLL, JOIN_TIMEOUT, || {
                Ok((!place.borrow().gotos.is_empty()).then_some(()))
            })
            .await
            .unwrap();
            let map = place.borrow().map.clone();
            events.publish(&packet(
                serde_json::json!({ "cmd": "moveToArea", "strMapName": map }),
            ));
            std::future::pending().await
        };
        tokio::select! {
            arrived = go_to(loader, &subscribe, username) => arrived,
            () = answer => unreachable!(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn going_to_a_player_finishes_in_their_room_and_cell() {
        let (loader, place) = traveller(Place {
            friend: Some(("yulgar", "Room")),
            transfer_lock: 5,
            ..in_map("battleon", "Enter")
        });
        assert_eq!(
            answered_go_to(&loader, &place, " player2 ").await,
            Ok(Arrival::Arrived)
        );
        assert_eq!(place.borrow().gotos, [Value::String("player2".into())]);
        assert_eq!(place.borrow().cell, "Room");

        let (loader, place) = traveller(Place {
            friend: Some(("yulgar", "Room")),
            state: State::Dead,
            ..in_map("battleon", "Enter")
        });
        let started = Instant::now();
        let (arrived, ()) = tokio::join!(answered_go_to(&loader, &place, "player2"), async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            place.borrow_mut().state = State::Idle;
        });
        assert_eq!(arrived, Ok(Arrival::Arrived));
        assert!(started.elapsed() >= Duration::from_secs(10));
        assert_eq!(place.borrow().gotos.len(), 1);

        let (loader, place) = traveller(Place {
            friend: Some(("yulgar", "Room")),
            state: State::Combat,
            ..in_map("battleon", "Enter")
        });
        assert_eq!(
            answered_go_to(&loader, &place, "player2").await,
            Ok(Arrival::Arrived)
        );
        {
            let place = place.borrow();
            assert_eq!(place.jumps, [vec!["Enter".into(), "Spawn".into()]]);
            assert_eq!(place.gotos.len(), 1);
        }

        let (loader, place) = traveller(in_map("battleon", "Enter"));
        assert_eq!(
            answered_go_to(&loader, &place, " ").await,
            Ok(Arrival::Missed)
        );
        assert!(place.borrow().gotos.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_who_arrives_during_the_cooldown_needs_no_area_packet() {
        for cell in ["Enter", "Room"] {
            let (loader, place) = traveller(Place {
                transfer_lock: 5,
                ..in_map("battleon", "Enter")
            });
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            let started = Instant::now();
            let (arrived, ()) = tokio::join!(go_to(&loader, &subscribe, "player2"), async {
                tokio::time::sleep(POLL).await;
                place.borrow_mut().friend = Some(("battleon", cell));
            });
            assert_eq!(arrived, Ok(Arrival::Arrived));
            assert_eq!(place.borrow().cell, cell);
            assert!(started.elapsed() < JUMP_TIMEOUT);
            assert_eq!(loader.count("players.get"), 0);
            assert_eq!(loader.count("world.isCellReady"), 1);
            assert!(!loader.moves().moving());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_goto_the_server_never_answers_makes_no_game_calls_while_it_waits() {
        let (loader, _) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let started = Instant::now();
        assert_eq!(
            go_to(&loader, &subscribe, "player2").await,
            Ok(Arrival::Missed)
        );
        assert_eq!(loader.calls().last(), Some(&"player.goToPlayer"));
        assert!(started.elapsed() >= JOIN_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn going_to_a_player_stops_when_the_server_refuses_or_cannot_find_them() {
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let answers = [
            (
                "warning",
                "Cannot goto to player in a Locked zone.",
                Arrival::Refused(Refusal::LockedZone),
            ),
            (
                "warning",
                "Room join failed, destination room is full.",
                Arrival::Refused(Refusal::RoomFull),
            ),
            (
                "server",
                "Player2 is ignoring goto requests.",
                Arrival::Refused(Refusal::IgnoringGoto),
            ),
            (
                "warning",
                "Player 'player2' could not be found.",
                Arrival::Missed,
            ),
        ];
        for (cmd, message, answer) in answers {
            let (loader, _) = traveller(in_map("battleon", "Enter"));
            let started = Instant::now();
            let (arrived, ()) = tokio::join!(go_to(&loader, &subscribe, "player2"), async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let other = serde_json::json!(["server", "-1", "You joined \"battleon-1\""]);
                let refused = serde_json::json!([cmd, "-1", message]);
                for body in [other, refused] {
                    events.publish(&packet(body));
                }
            });
            assert_eq!(arrived, Ok(answer));
            assert_eq!(started.elapsed(), Duration::from_secs(1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_join_that_lands_at_enter_moves_on_to_the_named_cell() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let started = Instant::now();
        let (joined, ()) = tokio::join!(
            join(
                &loader,
                &subscribe,
                "yulgar-1234",
                Public,
                Some("Room"),
                Some("Left")
            ),
            transfer_later(&place, &events, "yulgar-1234", "Enter", 0),
        );
        assert_eq!(joined, Ok(true));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
        let place = place.borrow();
        assert_eq!(place.cell, "Room");
        assert_eq!(place.jumps, [vec!["Room".into(), "Left".into()]]);
    }

    #[tokio::test(start_paused = true)]
    async fn joining_corrects_a_requested_pad_even_in_the_right_cell() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let (joined, ()) = tokio::join!(
            join(
                &loader,
                &subscribe,
                "forest",
                Public,
                Some("Enter"),
                Some("Right")
            ),
            transfer_later(&place, &events, "forest-5", "Enter", 0),
        );
        assert_eq!(joined, Ok(true));
        assert_eq!(place.borrow().pad, "Right");
        assert_eq!(
            join(&loader, &subscribe, "forest", Public, None, Some("Spawn")).await,
            Ok(true)
        );
        assert_eq!(place.borrow().pad, "Spawn");
        assert_eq!(place.borrow().joins.len(), 1);
        for (map, requested) in [("yulgar", "spawn"), ("forest", "Spawn")] {
            let area = format!("{map}-5");
            let (joined, ()) = tokio::join!(
                join(
                    &loader,
                    &subscribe,
                    map,
                    Public,
                    Some("Room"),
                    Some(requested)
                ),
                transfer_later(&place, &events, &area, "Room", 0),
            );
            assert_eq!(joined, Ok(true));
            assert_eq!(place.borrow().pad, "spawn");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn joining_another_map_corrects_the_case_of_the_cell() {
        for landing in ["room", "Enter"] {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            let (joined, ()) = tokio::join!(
                join(
                    &loader,
                    &subscribe,
                    "yulgar-1234",
                    Public,
                    Some("room"),
                    None
                ),
                transfer_later(&place, &events, "yulgar-1234", landing, 0),
            );
            assert_eq!(joined, Ok(true), "{landing}");
            assert_eq!(place.borrow().cell, "Room", "{landing}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn joining_another_room_of_the_current_map_waits_for_the_transfer() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let started = Instant::now();
        let ((joined, took), ()) = tokio::join!(
            async {
                let joined = join(&loader, &subscribe, "battleon-5", Public, None, None).await;
                (joined, started.elapsed())
            },
            transfer_later(&place, &events, "battleon-5", "Enter", 0),
        );
        assert_eq!(joined, Ok(true));
        assert!(took >= Duration::from_secs(1), "joined after {took:?}");
        assert_eq!(place.borrow().joins.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_canceled_join_cannot_finish_the_next_join_or_trigger_its_jump() {
        for answered in [false, true] {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            {
                let mut first =
                    std::pin::pin!(join(&loader, &subscribe, "forest-1111", Public, None, None));
                assert!(futures::poll!(&mut first).is_pending());
            }
            sleep(Duration::from_secs(3)).await;
            let mut second = std::pin::pin!(join(
                &loader,
                &subscribe,
                "forest-2222",
                Public,
                Some("r4"),
                Some("Left")
            ));
            assert!(futures::poll!(&mut second).is_pending());
            assert_eq!(place.borrow().joins.len(), 2);
            let calls = loader.total_calls();
            move_to_area(&place, &events, 43, "forest-1111", "Enter");
            assert!(futures::poll!(&mut second).is_pending());
            assert_eq!(loader.total_calls(), calls);
            assert!(place.borrow().jumps.is_empty());
            if answered {
                move_to_area(&place, &events, 44, "Forest-2222", "Enter");
                assert_eq!(second.await, Ok(true));
                assert_eq!(place.borrow().jumps, [vec!["r4".into(), "Left".into()]]);
            } else {
                assert_eq!(second.await, Ok(false));
                assert_eq!(loader.total_calls(), calls);
                assert!(place.borrow().jumps.is_empty());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_matching_reply_is_insufficient_if_another_room_loaded() {
        for actual in ["forest-1111", "house-2222"] {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            let mut joined = std::pin::pin!(join(
                &loader,
                &subscribe,
                "forest-2222",
                Public,
                Some("r4"),
                Some("Left")
            ));
            assert!(futures::poll!(&mut joined).is_pending());
            move_to_area(&place, &events, 43, "forest-2222", "Enter");
            move_to_area(&place, &events, 44, actual, "Enter");
            assert_eq!(joined.await, Ok(false), "{actual}");
            assert_eq!(loader.count("world.getCells"), 0);
            assert!(place.borrow().jumps.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_default_join_keeps_the_server_spawn_in_public_and_random_rooms() {
        for (target, area) in [
            ("forest", "forest-5"),
            ("forest-100000", "forest-41983"),
            ("forest-999999", "forest-3012"),
            ("other-map-005", "Other-Map-5"),
        ] {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            let (joined, ()) = tokio::join!(
                join(&loader, &subscribe, target, Public, None, None),
                transfer_later(&place, &events, area, "r2", 0),
            );
            assert_eq!(joined, Ok(true), "{target}");
            assert_eq!(place.borrow().cell, "r2", "{target}");
            assert_eq!(loader.count("world.getCells"), 0);
            assert_eq!(loader.count("player.jump"), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_default_join_can_land_without_the_map_file() {
        let unavailable = BridgeError::Native("map file unavailable".into());
        for (cell, pad, expected) in [
            (None, None, Ok(true)),
            (Some("Enter"), None, Err(unavailable.clone())),
            (None, Some("Spawn"), Err(unavailable.clone())),
        ] {
            let (game, place) = traveller(in_map("battleon", "Enter"));
            let error = unavailable.clone();
            let loader = FakeLoader::new(move |callback, args| match callback {
                "world.getCells" => Err(error.clone()),
                _ => game.call(callback, args.to_vec()),
            });
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            let (joined, ()) = tokio::join!(
                join(&loader, &subscribe, "yulgar", Public, cell, pad),
                transfer_later(&place, &events, "yulgar-5", "Enter", 0),
            );
            assert_eq!(joined, expected, "{cell:?} {pad:?}");
            assert_eq!(
                loader.count("world.getCells"),
                usize::from(expected.is_err())
            );
            assert_eq!(
                loader.count("world.isCellReady"),
                usize::from(expected.is_ok())
            );
            assert_eq!(loader.count("player.jump"), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn joining_waits_until_the_avatar_has_loaded() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let (joined, ()) = tokio::join!(
            join(&loader, &subscribe, "yulgar", Public, None, None),
            transfer_later(&place, &events, "yulgar-5", "Enter", 5),
        );
        assert_eq!(joined, Ok(true));
        assert_eq!(place.borrow().art, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn joining_the_current_map_or_room_jumps_only_to_a_named_cell() {
        for target in ["Battleon", "battleon-1"] {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                join(&loader, &subscribe, target, Public, Some("r2"), None).await,
                Ok(true),
                "{target}"
            );
            assert!(place.borrow().joins.is_empty(), "{target}");
            assert_eq!(
                place.borrow().jumps,
                [vec!["r2".into(), "Spawn".into()]],
                "{target}"
            );

            let (loader, place) = traveller(in_map("battleon", "r5"));
            assert_eq!(
                join(&loader, &subscribe, target, Public, None, None).await,
                Ok(true),
                "{target}"
            );
            assert!(place.borrow().joins.is_empty(), "{target}");
            assert!(place.borrow().jumps.is_empty(), "{target}");

            place.borrow_mut().cell_busy = true;
            assert_eq!(
                join(&loader, &subscribe, target, Public, None, None).await,
                Ok(false),
                "{target}"
            );
            assert!(place.borrow().jumps.is_empty(), "{target}");
        }
    }

    const EVENT_LOCKED: &str = r#"%xt%warning%-1%"futurewardage" map is locked until event begins. Get 'Portal to Dark Birthday Event' house item from /BaseCamp to unlock.%"#;

    fn str_response(packet: &str) -> Event {
        let fields: Vec<_> = packet.trim_matches('%').split('%').skip(1).collect();
        let params = serde_json::json!({ "type": "str", "dataObj": fields });
        Event::parse(
            "onExtensionResponse",
            &[Value::List(vec![
                "str".into(),
                fields[0].to_owned().into(),
                params.to_string().into(),
            ])],
        )
        .unwrap()
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_join_the_server_never_answers_or_refuses_returns_false() {
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        for target in ["yulgar", "battleon-5"] {
            let (loader, _) = traveller(in_map("battleon", "Enter"));
            events.publish(&packet(
                serde_json::json!({"cmd":"moveToArea","areaName":"battleon-1"}),
            ));
            assert_eq!(
                join(&loader, &subscribe, target, Public, None, None).await,
                Ok(false),
                "{target}"
            );
        }

        for (target, packet) in [
            (
                "yulgar-9999",
                "%xt%warning%-1%Room join failed, destination room is full.%",
            ),
            (
                "Mogloween-9999",
                r#"%xt%warning%-1%"mogloween" is not available.%"#,
            ),
            ("FutureWardAge-9999", EVENT_LOCKED),
            (
                "yulgar",
                r#"%xt%warning%-1%"yulgar" map is locked until event begins.%"#,
            ),
        ] {
            let (loader, _) = traveller(in_map("battleon", "Enter"));
            let started = Instant::now();
            let (joined, ()) = tokio::join!(
                join(&loader, &subscribe, target, Public, None, None),
                async {
                    sleep(Duration::from_secs(1)).await;
                    events.publish(&str_response(packet));
                }
            );
            assert_eq!(joined, Ok(false), "{target}");
            assert_eq!(started.elapsed(), Duration::from_secs(1), "{target}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn joining_ignores_refusals_for_a_goto_or_another_map() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let (joined, ()) = tokio::join!(
            join(&loader, &subscribe, "yulgar", Public, None, None),
            async {
                sleep(Duration::from_millis(100)).await;
                for packet in [
                    "%xt%warning%-1%Cannot goto to player in a Locked zone.%",
                    r#"%xt%warning%-1%"mogloween" is not available.%"#,
                    EVENT_LOCKED,
                    r#"%xt%warning%-1%"yulgar" map is locked for maintenance.%"#,
                    r#"%xt%warning%-1%The "yulgar" map is locked until event begins.%"#,
                ] {
                    events.publish(&str_response(packet));
                }
                transfer_later(&place, &events, "yulgar-5", "Enter", 0).await;
            }
        );
        assert_eq!(joined, Ok(true));
    }

    #[tokio::test(start_paused = true)]
    async fn travel_to_a_cell_the_map_does_not_have_fails_without_waiting() {
        let (loader, place) = traveller(in_map("battleon", "Enter"));
        let started = Instant::now();
        assert_eq!(jump(&loader, "Nowhere", None, true).await, Ok(false));
        assert_eq!(jump(&loader, "enter", None, false).await, Ok(false));
        assert!(place.borrow().jumps.is_empty());

        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let ((joined, took), ()) = tokio::join!(
            async {
                let joined =
                    join(&loader, &subscribe, "yulgar", Public, Some("Nowhere"), None).await;
                (joined, started.elapsed())
            },
            transfer_later(&place, &events, "yulgar-5", "Enter", 0),
        );
        assert_eq!(joined, Ok(false));
        assert!(took < Duration::from_secs(3), "gave up after {took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_auto_corrected_jump_lands_on_a_cell_and_pad_the_map_has() {
        let cases: [(&str, Option<&str>, bool, &[[&str; 2]]); 11] = [
            ("\tENTER ", Some("Right"), true, &[["Enter", "Right"]]),
            ("enter", Some("Right"), true, &[["Enter", "Right"]]),
            (
                "Room",
                Some("right"),
                true,
                &[["Room", "right"], ["Room", "Right"]],
            ),
            ("Room", None, true, &[["Room", "Spawn"], ["Room", "spawn"]]),
            ("r2", Some("Top"), true, &[["r2", "Top"], ["r2", "Left"]]),
            (
                "Enter",
                Some("Top"),
                true,
                &[["Enter", "Top"], ["Enter", "Spawn"]],
            ),
            ("Room", Some("None"), true, &[["Room", "None"]]),
            ("Room", Some("spawn"), true, &[["Room", "spawn"]]),
            ("Room", Some("Forge"), true, &[["Room", "Forge"]]),
            ("Room", Some("Top"), false, &[["Room", "Top"]]),
            ("r2", None, true, &[["r2", "Spawn"]]),
        ];
        for (cell, pad, auto_correct, expected) in cases {
            let (loader, place) = traveller(in_map("battleon", "Enter"));
            assert_eq!(
                jump(&loader, cell, pad, auto_correct).await,
                Ok(true),
                "{cell} {pad:?}"
            );
            let expected: Vec<Vec<Value>> = expected
                .iter()
                .map(|jump| jump.map(|text| Value::String(text.into())).to_vec())
                .collect();
            assert_eq!(place.borrow().jumps, expected, "{cell} {pad:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn travel_fails_when_the_player_is_logged_out() {
        let (loader, place) = traveller(Place {
            logged_in: false,
            ..in_map("battleon", "Enter")
        });
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            join(&loader, &subscribe, "yulgar", Public, None, None).await,
            Ok(false)
        );
        assert_eq!(jump(&loader, "r2", None, true).await, Ok(false));
        assert!(place.borrow().joins.is_empty() && place.borrow().jumps.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_diagnostic_never_changes_a_failed_jumps_result() {
        let _debug = debug_logs();
        let loader = FakeLoader::new(|callback, _| match callback {
            "player.getReadiness" => Ok(readiness(true, true, true)),
            "player.hasAvatar" => Ok(Value::Bool(true)),
            "world.getCells" => Ok(Value::List(vec![Value::String("r2".into())])),
            "player.jump" => Ok(Value::Undefined),
            "world.isCellReady" => Ok(Value::Bool(false)),
            "flash.getGameObject" | "flash.isNull" => Err(BridgeError::Threw {
                callback,
                message: "the map is null".into(),
            }),
            other => panic!("unexpected call {other}"),
        });
        assert_eq!(jump(&loader, "r2", None, true).await, Ok(false));
        assert!(loader.count("flash.getGameObject") > 0);
    }

    fn sent(packet: &str) -> Event {
        Event::SmartFoxDebug {
            line: format!("[Sending - STR]: {packet}\n"),
        }
    }

    struct Watched {
        loader: Rc<FakeLoader>,
        events: Rc<Events>,
        in_r2: Rc<std::cell::Cell<bool>>,
        landing: tokio::task::JoinHandle<()>,
    }

    async fn watched() -> Watched {
        let in_r2 = Rc::new(std::cell::Cell::new(false));
        let ready = in_r2.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, args| match callback {
            "world.isCellReady" => Ok(Value::Bool(ready.get() && args[0] == "r2".into())),
            other => panic!("unexpected call {other}"),
        }));
        let events = Rc::new(Events::default());
        let landing = tokio::task::spawn_local(land_moves(loader.clone(), {
            let events = events.clone();
            move |wants| events.subscribe(wants)
        }));
        tokio::task::yield_now().await;
        Watched {
            loader,
            events,
            in_r2,
            landing,
        }
    }

    async fn jumper(
        mut ready: impl FnMut(&Events) -> bool + 'static,
    ) -> (Rc<FakeLoader>, Rc<Events>, tokio::task::JoinHandle<()>) {
        let events = Rc::new(Events::default());
        let sends = events.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => Value::Number(3.0),
                "world.getCells" => Value::List(vec!["r2".into()]),
                "player.jump" => {
                    sends.publish(&sent("%xt%zm%moveToCell%1%r2%Spawn%"));
                    Value::Undefined
                }
                "world.isCellReady" => Value::Bool(ready(&sends)),
                other => panic!("unexpected call {other}"),
            })
        }));
        let landing = tokio::task::spawn_local(land_moves(loader.clone(), {
            let events = events.clone();
            move |wants| events.subscribe(wants)
        }));
        tokio::task::yield_now().await;
        (loader, events, landing)
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_the_game_sends_stops_fights_before_any_task_runs_again() {
        let Watched { loader, events, .. } = watched().await;
        let calm = loader.moves().calm().await;
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        assert!(loader.moves().moving());
        assert!(calm.broken());
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn landing_a_cell_move_makes_one_game_call_per_poll_and_nothing_else_makes_any() {
        let Watched {
            loader,
            events,
            in_r2,
            ..
        } = watched().await;
        events.publish(&sent("%xt%zm%afk%1%true%"));
        events.publish(&Event::SmartFoxDebug {
            line: "[ RECEIVED ]: %xt%uotls%-1%player2%strFrame:r2%, (len: 36)".into(),
        });
        events.publish(&str_response("%xt%warning%-1%Ally could not be found.%"));
        assert!(!loader.moves().moving());

        for transfer in [
            "%xt%zm%cmd%1%tfer%player1%yulgar%Enter%Spawn%",
            "%xt%zm%cmd%1%goto%player2%",
            "%xt%zm%house%1%player1%",
        ] {
            events.publish(&sent(transfer));
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert!(loader.moves().moving(), "{transfer}");
        }
        assert_eq!(loader.total_calls(), 0);

        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::time::sleep(POLL * 2 + POLL / 2).await;
        assert!(loader.moves().moving());
        assert_eq!(loader.calls(), ["world.isCellReady"; 3]);
        in_r2.set(true);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!loader.moves().moving());
        assert_eq!(loader.calls(), ["world.isCellReady"; 4]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_sent_while_one_of_miras_own_is_under_way_is_left_to_it() {
        let Watched { loader, events, .. } = watched().await;
        let moving = loader.moves().begin();
        let begun = loader.moves().begun();
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(loader.moves().begun(), begun);
        loader.moves().land_all();
        drop(moving);
        assert!(!loader.moves().moving());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_sent_while_one_of_miras_own_is_under_way_lands_when_that_one_gives_up() {
        let Watched {
            loader,
            events,
            in_r2,
            ..
        } = watched().await;
        let moving = loader.moves().begin();
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(loader.total_calls(), 0);
        drop(moving);
        tokio::time::sleep(POLL / 2).await;
        assert!(loader.moves().moving());
        in_r2.set(true);
        tokio::time::sleep(POLL).await;
        assert!(!loader.moves().moving());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn one_of_miras_own_moves_lands_itself_with_no_call_from_the_landing_task() {
        let (loader, _, landing) = jumper(|_| true).await;

        let begun = loader.moves().begun();
        assert!(jump(&loader, "r2", Some("Spawn"), false).await.unwrap());
        assert!(!loader.moves().moving());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!loader.moves().moving());
        assert_eq!(loader.moves().begun(), begun + 1);
        assert_eq!(loader.count("world.isCellReady"), 1);
        landing.abort();
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn an_event_lock_only_releases_a_transfer_to_the_named_map() {
        let Watched { loader, events, .. } = watched().await;
        for (packet, moving) in [
            ("%xt%zm%cmd%1%goto%player2%", true),
            ("%xt%zm%cmd%1%tfer%player1%yulgar%Enter%Spawn%", true),
            (
                "%xt%zm%cmd%1%tfer%player1%FutureWardAge-9999%Enter%Spawn%",
                false,
            ),
        ] {
            events.publish(&sent(packet));
            events.publish(&str_response(EVENT_LOCKED));
            tokio::task::yield_now().await;
            assert_eq!(loader.moves().moving(), moving, "{packet}");
        }
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_sent_as_a_refusal_arrives_keeps_fights_paused() {
        for next in [
            "%xt%zm%moveToCell%1%r2%Left%",
            "%xt%zm%cmd%1%tfer%player1%yulgar-2%Enter%Spawn%",
        ] {
            tokio::task::LocalSet::new()
                .run_until(async {
                    let Watched { loader, events, .. } = watched().await;
                    events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar-1%Enter%Spawn%"));
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    events.publish(&str_response("%xt%warning%-1%Room yulgar-1 is full.%"));
                    events.publish(&sent(next));
                    tokio::time::sleep(POLL / 2).await;
                    assert!(loader.moves().moving(), "{next}");
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_the_game_sent_earlier_adds_no_polls_to_one_of_miras_own() {
        let (loader, events, landing) = jumper(|_| false).await;
        events.publish(&sent("%xt%zm%cmd%1%goto%player2%"));
        tokio::task::yield_now().await;

        let jumping = tokio::task::spawn_local({
            let loader = loader.clone();
            async move { jump(&loader, "r2", Some("Spawn"), false).await }
        });
        tokio::time::sleep(POLL * 2 + POLL / 2).await;
        assert_eq!(loader.count("world.isCellReady"), 3);
        assert!(loader.moves().moving());
        jumping.abort();
        landing.abort();
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_the_game_sent_stays_held_after_one_of_miras_own_gives_up() {
        let Watched { loader, events, .. } = watched().await;
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        let moving = loader.moves().begin();
        tokio::task::yield_now().await;
        drop(moving);
        tokio::time::sleep(POLL / 2).await;
        assert!(loader.moves().moving());

        events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar-1%Enter%Spawn%"));
        tokio::task::yield_now().await;
        let moving = loader.moves().begin();
        events.publish(&str_response("%xt%warning%-1%Room yulgar-1 is full.%"));
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::task::yield_now().await;
        drop(moving);
        tokio::time::sleep(POLL / 2).await;
        assert!(loader.moves().moving());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn the_landing_poll_rests_while_one_of_miras_own_moves_is_under_way() {
        let Watched {
            loader,
            events,
            in_r2,
            ..
        } = watched().await;
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::task::yield_now().await;
        assert_eq!(loader.count("world.isCellReady"), 1);

        let moving = loader.moves().begin();
        tokio::time::sleep(POLL * 2 + POLL / 2).await;
        assert_eq!(loader.count("world.isCellReady"), 1);

        drop(moving);
        in_r2.set(true);
        tokio::time::sleep(POLL).await;
        assert!(!loader.moves().moving());
        assert_eq!(loader.count("world.isCellReady"), 2);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn one_of_miras_own_moves_does_not_land_a_move_the_game_sent_after_it() {
        let mut polls = 0;
        let (loader, _, landing) = jumper(move |events| {
            polls += 1;
            if polls == 1 {
                events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar%"));
            }
            polls > 1
        })
        .await;

        assert!(jump(&loader, "r2", Some("Spawn"), false).await.unwrap());
        assert!(loader.moves().moving());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(loader.moves().moving());
        landing.abort();
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn one_of_miras_own_moves_that_sends_nothing_lands_nothing() {
        let events = Rc::new(Events::default());
        let loader = Rc::new(FakeLoader::new(|callback, _| {
            Ok(match callback {
                "player.getReadiness" => Value::Number(3.0),
                "world.getCells" => Value::List(vec!["r2".into()]),
                "player.jump" => Value::Undefined,
                "world.isCellReady" => Value::Bool(true),
                other => panic!("unexpected call {other}"),
            })
        }));
        let landing = tokio::task::spawn_local(land_moves(loader.clone(), {
            let events = events.clone();
            move |wants| events.subscribe(wants)
        }));
        tokio::task::yield_now().await;
        events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar%"));
        tokio::task::yield_now().await;

        assert!(jump(&loader, "r2", Some("Spawn"), false).await.unwrap());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(loader.moves().moving());
        landing.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_transfer_leaves_the_cell_move_sent_before_it_held() {
        for guarded in [true, false] {
            tokio::task::LocalSet::new()
                .run_until(async {
                    let Watched {
                        loader,
                        events,
                        in_r2,
                        ..
                    } = watched().await;
                    let moving = guarded.then(|| loader.moves().begin());
                    events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
                    tokio::task::yield_now().await;
                    events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar-1%Enter%Spawn%"));
                    tokio::task::yield_now().await;
                    events.publish(&str_response("%xt%warning%-1%Room yulgar-1 is full.%"));
                    tokio::task::yield_now().await;
                    drop(moving);
                    tokio::time::sleep(POLL / 2).await;
                    assert!(loader.moves().moving(), "guarded: {guarded}");
                    in_r2.set(true);
                    tokio::time::sleep(POLL).await;
                    assert!(!loader.moves().moving(), "guarded: {guarded}");
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_refused_transfer_adds_no_poll_for_a_jump_of_miras_own_that_landed() {
        let (loader, events, landing) = jumper(|_| true).await;

        let joining = loader.moves().begin();
        assert!(jump(&loader, "r2", Some("Spawn"), false).await.unwrap());
        tokio::task::yield_now().await;
        events.publish(&sent("%xt%zm%cmd%1%tfer%player1%yulgar-1%Enter%Spawn%"));
        tokio::task::yield_now().await;
        events.publish(&str_response("%xt%warning%-1%Room yulgar-1 is full.%"));
        tokio::task::yield_now().await;
        drop(joining);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!loader.moves().moving());
        assert_eq!(loader.count("world.isCellReady"), 1);
        landing.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_cell_move_put_back_after_a_refusal_adds_no_poll_once_its_own_move_lands_it() {
        for transfers_again in [false, true] {
            tokio::task::LocalSet::new()
                .run_until(async {
                    let in_r2 = Rc::new(std::cell::Cell::new(false));
                    let ready = in_r2.clone();
                    let (loader, events, landing) = jumper(move |_| ready.get()).await;
                    let refused = |room: &str| {
                        events.publish(&sent(&format!(
                            "%xt%zm%cmd%1%tfer%player1%{room}%Enter%Spawn%"
                        )));
                        events.publish(&str_response(&format!(
                            "%xt%warning%-1%Room {room} is full.%"
                        )));
                    };

                    let joining = loader.moves().begin();
                    let jumping = tokio::task::spawn_local({
                        let loader = loader.clone();
                        async move { jump(&loader, "r2", Some("Spawn"), false).await }
                    });
                    tokio::task::yield_now().await;
                    refused("yulgar-1");
                    tokio::task::yield_now().await;
                    in_r2.set(true);
                    assert_eq!(jumping.await.unwrap(), Ok(true));
                    let polls = loader.count("world.isCellReady");
                    if transfers_again {
                        refused("yulgar-2");
                        tokio::task::yield_now().await;
                    }
                    drop(joining);
                    tokio::time::sleep(POLL / 2).await;
                    assert!(!loader.moves().moving(), "again: {transfers_again}");
                    assert_eq!(loader.count("world.isCellReady"), polls);
                    landing.abort();
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_move_sent_after_the_landing_task_fell_behind_is_held_until_it_lands() {
        let Watched {
            loader,
            events,
            in_r2,
            ..
        } = watched().await;
        for _ in 0..=crate::bridge::MAILBOX_CAPACITY {
            events.publish(&sent("%xt%zm%cmd%1%goto%player2%"));
        }
        tokio::task::yield_now().await;
        assert!(!loader.moves().moving());

        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        tokio::time::sleep(POLL / 2).await;
        assert!(loader.moves().moving());
        in_r2.set(true);
        tokio::time::sleep(POLL).await;
        assert!(!loader.moves().moving());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn fights_resume_when_the_tab_disconnects_or_stops_watching_its_moves() {
        let Watched {
            loader,
            events,
            landing,
            ..
        } = watched().await;
        events.publish(&sent("%xt%zm%cmd%1%goto%player2%"));
        assert!(loader.moves().moving());
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        tokio::task::yield_now().await;
        assert!(!loader.moves().moving());

        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        assert!(loader.moves().moving());
        landing.abort();
        assert!(landing.await.unwrap_err().is_cancelled());
        assert!(!loader.moves().moving());
        events.publish(&sent("%xt%zm%moveToCell%1%r2%Left%"));
        assert!(!loader.moves().moving());
    }

    #[test]
    fn identity_reads_the_players_own_name_guild_level_and_class() {
        let data = |guild: Value| {
            Value::Object(
                [
                    ("strUsername".to_owned(), Value::String("player1".into())),
                    ("guild".to_owned(), guild),
                    ("intLevel".to_owned(), Value::Number(86.0)),
                    (
                        "strClassName".to_owned(),
                        Value::String("Blaze Binder".into()),
                    ),
                ]
                .into(),
            )
        };
        let guild = Value::Object([("Name".to_owned(), Value::String("Guild One".into()))].into());
        assert_eq!(
            identity_of(&data(guild)),
            Some(Identity {
                name: "player1".into(),
                guild: Some("Guild One".into()),
                level: Some(86),
                class: Some("Blaze Binder".into()),
            })
        );
        assert_eq!(
            identity_of(&data(Value::Null)),
            Some(Identity {
                name: "player1".into(),
                guild: None,
                level: Some(86),
                class: Some("Blaze Binder".into()),
            })
        );
        assert_eq!(identity_of(&Value::Null), None);
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn player_position_is_absent_until_the_avatar_is_drawn() {
        use serde_json::json;

        let (_player, bridge) = as3_fixture("as3/tests/reads", "target/position.swf");
        let position = || super::position(&bridge);
        let set_world = |world| bridge.call("setWorld", vec![from_json(world)]).unwrap();

        assert_eq!(position(), Ok(None));
        set_world(json!({"myAvatar": {"pMC": null}}));
        assert_eq!(position(), Ok(None));
        set_world(json!({"myAvatar": {"pMC": {"x": 10.5, "y": 20}}}));
        assert_eq!(position(), Ok(Some((10.5, 20.0))));
        set_world(json!(null));
        assert_eq!(position(), Ok(None));
    }

    fn updates(name: &str, changes: serde_json::Value) -> [Event; 3] {
        [
            serde_json::json!({ "cmd": "uotls", "unm": name, "o": changes }),
            serde_json::json!({ "cmd": "cb", "p": { name: changes } }),
            serde_json::json!({ "cmd": "ct", "p": { name: changes } }),
        ]
        .map(packet)
    }

    #[tokio::test(start_paused = true)]
    async fn a_respawn_wait_ends_when_the_player_revives() {
        let alive = Rc::new(Cell::new(false));
        let state = alive.clone();
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.isAlive" => Value::Bool(state.get()),
                "flash.getGameObjectS" => Value::String(r#""Hero""#.into()),
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        let hurt = updates("Rival", serde_json::json!({ "intHP": 50 }));
        let moving = updates("Hero", serde_json::json!({ "strFrame": "r2" }));
        for revival in updates("hero", serde_json::json!({ "intHP": 100, "intState": 1 })) {
            alive.set(false);
            let before = loader.count("player.isAlive");
            let started = Instant::now();
            let (revived, ()) = tokio::join!(respawned(&loader, &subscribe), async {
                for _ in 0..29 {
                    sleep(Duration::from_millis(100)).await;
                    for update in hurt.iter().chain(&moving) {
                        events.publish(update);
                    }
                }
                sleep(Duration::from_millis(50)).await;
                alive.set(true);
                events.publish(&revival);
            });
            assert_eq!(revived, Ok(true));
            assert_eq!(started.elapsed(), Duration::from_millis(2_950));
            assert_eq!(loader.count("player.isAlive") - before, 4);
        }

        alive.set(false);
        let before = loader.count("player.isAlive");
        let started = Instant::now();
        assert_eq!(respawned(&loader, &subscribe).await, Ok(false));
        assert_eq!(started.elapsed(), RESPAWN_TIMEOUT);
        assert_eq!(loader.count("player.isAlive") - before, 13);
    }

    #[tokio::test(start_paused = true)]
    async fn resting_until_full_ends_when_the_last_recovery_arrives() {
        let hp = Rc::new(Cell::new(40));
        let state = hp.clone();
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" | "player.rest" => Value::Bool(true),
                "player.isFullyRested" => Value::Bool(state.get() == 100),
                "flash.getGameObjectS" => Value::String(r#""Hero""#.into()),
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let subscribe = |wants| events.subscribe(wants);
        for kind in 0..3 {
            hp.set(40);
            let before = loader.count("player.isFullyRested");
            let started = Instant::now();
            let (rested, ()) = tokio::join!(rest(&loader, &subscribe, true), async {
                for (stat, healed) in [("intHP", 60), ("intHP", 80), ("intMP", 100)] {
                    sleep(Duration::from_millis(1_950)).await;
                    hp.set(healed);
                    events.publish(&updates("Hero", serde_json::json!({ stat: healed }))[kind]);
                }
            });
            assert_eq!(rested, Ok(true));
            assert_eq!(started.elapsed(), Duration::from_millis(5_850));
            assert_eq!(loader.count("player.isFullyRested") - before, 8);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn immediate_combat_exits_do_not_accumulate_mailboxes_between_packets() {
        let events = Events::default();
        let listener = events.subscribe(|_| true);
        let initial_capacity = events.mailbox_capacity();
        let loader = FakeLoader::new(|callback, _| match callback {
            "player.getAvatarState" => Ok(Value::Number(1.0)),
            other => panic!("unexpected call {other}"),
        });
        for _ in 0..4096 {
            let exit = wait_for_combat_exit(&loader, |wants| events.subscribe(wants), None);
            assert_eq!(exit.await, Ok(true));
        }
        assert_eq!(loader.total_calls(), 4096);
        assert_eq!(events.mailbox_capacity(), initial_capacity);
        events.publish(&Event::Loaded);
        assert_eq!(listener.next().await, Ok(Event::Loaded));
    }

    #[test]
    fn a_move_the_game_sends_during_a_call_has_stopped_fights_when_the_call_returns() {
        use std::task::{Context, Waker};

        let (_player, bridge) = fixture();
        let subscriber = bridge.clone();
        let mut landing = Box::pin(land_moves(bridge.clone(), move |wants| {
            subscriber.subscribe(wants)
        }));
        assert!(
            landing
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        let send = |packet: &str| {
            bridge
                .call(
                    "probe.send",
                    vec![format!("[Sending - STR]: {packet}\n").into()],
                )
                .unwrap();
        };
        send("%xt%zm%afk%1%true%");
        assert!(!bridge.moves().moving());
        send("%xt%zm%moveToCell%1%r2%Left%");
        assert!(bridge.moves().moving());
        drop(landing);
        assert!(!bridge.moves().moving());
    }
}
