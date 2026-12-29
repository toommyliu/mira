use std::{cmp::Reverse, collections::BTreeMap, time::Duration};

use serde::{Deserialize, Deserializer, Serialize};

use super::{
    POLL, Readiness, State,
    arguments::Name,
    arrive, auras,
    events::{GameEvent, GameEventKind, LoaderIdentity},
    inventory::{row, rows, texts},
    player, poll, same_name, wait_for_action, wait_until_ready,
};
use crate::bridge::{
    self, BridgeError, Event, Format, GameAction, Lagged, Loader, Packet, Packets, Subscription,
    Value,
    packets::{disconnected, wire},
};

const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const DROPS_TIMEOUT: Duration = Duration::from_secs(5);
const MOVE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) use mira_protocol::{Drop, MonMapId, Monster, MonsterId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub(crate) enum MonsterQuery {
    Name(Name),
    MonMapId {
        #[serde(deserialize_with = "MonMapId::deserialize_query")]
        mon_map_id: MonMapId,
    },
    InvalidMonMapId {
        #[serde(rename = "monMapId")]
        value: f64,
    },
}

impl MonsterQuery {
    fn lookup_key(&self) -> Option<Value> {
        match self {
            Self::Name(name) => Some(Value::String(name.key())),
            Self::MonMapId { mon_map_id } => Some(Value::Number(f64::from(mon_map_id.0))),
            Self::InvalidMonMapId { .. } => None,
        }
    }

    pub(super) fn matches(&self, monster: &Monster) -> bool {
        self.picks(monster.mon_map_id, &monster.name)
    }

    fn picks(&self, mon_map_id: MonMapId, monster_name: &str) -> bool {
        match self {
            MonsterQuery::Name(name) => name.as_str() == "*" || name.matches(monster_name),
            MonsterQuery::MonMapId { mon_map_id: wanted } => mon_map_id == *wanted,
            MonsterQuery::InvalidMonMapId { .. } => false,
        }
    }
}

pub(crate) fn cell_state(loader: &impl Loader) -> String {
    if let Some(s) = loader.session() {
        return s.read(|w| format!("{} {} {}", w.room.name, w.me.cell, w.me.pad));
    }

    let mut state = Vec::new();
    for path in [
        "world.mapEntered",
        "world.mapLoadInProgress",
        "world.strFrame",
        "world.strPad",
        "world.bitWalk",
        "world.map.currentLabel",
        "world.map.isPlaying",
    ] {
        let value = match bridge::flash::get_game_object(loader, path) {
            Ok(value) => value.unwrap_or_else(|| "null".into()),
            Err(error) => format!("unreadable ({error})"),
        };
        state.push(format!("{path}={value}"));
    }
    for path in ["world.map.stage", "world.myAvatar.pMC.stage"] {
        let value = match bridge::flash::is_null(loader, path) {
            Ok(null) => (!null).to_string(),
            Err(error) => format!("unreadable ({error})"),
        };
        state.push(format!("{path}={value}"));
    }
    state.join(" ")
}

#[expect(clippy::disallowed_methods, reason = "lists every cell on the map")]
pub(crate) fn cells(loader: &impl Loader) -> Result<Vec<String>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            w.room.map.as_ref().map_or_else(
                || {
                    let mut known = vec![w.me.cell.clone()];
                    if !w.me.cell.eq_ignore_ascii_case("Enter") {
                        known.push("Enter".to_owned());
                    }
                    for m in &w.room.monsters {
                        if !known.contains(&m.cell) {
                            known.push(m.cell.clone());
                        }
                    }
                    known
                },
                |map| map.cells.iter().map(|c| c.name.clone()).collect(),
            )
        }));
    }

    Ok(texts(bridge::world::get_cells(loader)?))
}

#[expect(clippy::disallowed_methods, reason = "lists all pads in the cell")]
pub(crate) fn cell_pads(loader: &impl Loader) -> Result<Vec<String>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            w.room
                .map
                .as_ref()
                .and_then(|m| m.cell(&w.me.cell))
                .map_or_else(Vec::new, |c| {
                    c.pads.iter().map(|p| p.name.clone()).collect()
                })
        }));
    }

    Ok(texts(bridge::world::get_cell_pads(loader)?))
}

pub(crate) const PADS: [&str; 8] = [
    "Spawn", "Center", "Left", "Right", "Top", "Bottom", "Up", "Down",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Location {
    pub(crate) map: String,
    pub(crate) room: Option<u32>,
    pub(crate) house: Option<String>,
    pub(crate) cell: String,
    pub(crate) pad: String,
}

pub(crate) const HOUSE: &str = "house";

impl Location {
    fn read(fields: &BTreeMap<String, Value>) -> Option<Self> {
        let text = |key| match fields.get(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        Some(Self {
            map: text("map")?.clone(),
            room: text("area").and_then(|area| room_in(area)),
            house: text("house").filter(|owner| !owner.is_empty()).cloned(),
            cell: text("cell")?.clone(),
            pad: text("pad").cloned().unwrap_or_default(),
        })
    }

    pub(crate) fn same_map(&self, other: &Self) -> bool {
        self.map == other.map && self.room == other.room && self.house == other.house
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Arrival {
    pub(crate) location: Location,
    pub(crate) identity: Option<player::Identity>,
    pub(crate) joined: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct JumpChoices {
    pub(crate) cells: Option<Vec<String>>,
    pub(crate) pads: Vec<String>,
}

pub(crate) async fn jump_choices(
    loader: &impl Loader,
    here: &Location,
    include_cells: bool,
) -> Result<Option<JumpChoices>, BridgeError> {
    if let Some(s) = loader.session() {
        let Some(location) = s.read(location) else {
            return Ok(None);
        };
        if !location.same_map(here) || location.cell != here.cell {
            return Ok(None);
        }
        return Ok(Some(JumpChoices {
            cells: include_cells.then(|| cells(loader)).transpose()?,
            pads: cell_pads(loader)?,
        }));
    }

    let choices = poll(POLL, MOVE_TIMEOUT, || {
        #[expect(
            clippy::disallowed_methods,
            reason = "the jump menu needs all choices from the same map and cell"
        )]
        let mut fields = match bridge::world::get_jump_choices(loader, include_cells) {
            Ok(Value::Null) => return Ok(Some(None)),
            Ok(Value::Object(fields)) => fields,
            Ok(_) | Err(BridgeError::Threw { .. } | BridgeError::NotReady(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(at) = Location::read(&fields) else {
            return Ok(None);
        };
        if !at.same_map(here) || at.cell != here.cell {
            return Ok(None);
        }
        let Some(pads @ Value::List(_)) = fields.remove("pads") else {
            return Ok(None);
        };
        let cells = if include_cells {
            let Some(cells @ Value::List(_)) = fields.remove("cells") else {
                return Ok(None);
            };
            Some(texts(cells))
        } else {
            None
        };
        Ok(Some(Some(JumpChoices {
            cells,
            pads: texts(pads),
        })))
    })
    .await?;
    Ok(choices.flatten())
}

pub(crate) fn moves(event: &Event) -> bool {
    match event {
        Event::SmartFoxDebug { .. } => {
            matches!(departure::<&str>(event), Some(Departure::Cell { .. }))
        }
        event => GameEventKind::MapJoined.wants(event) || GameEventKind::CellChanged.wants(event),
    }
}

enum Settle {
    Map {
        name: String,
        at: Option<(String, String)>,
    },
    At {
        cell: String,
        pad: String,
    },
    Left,
}

impl Settle {
    fn then(self, later: Settle) -> Settle {
        match (self, later) {
            (Settle::Map { name, .. }, Settle::At { cell, pad }) => Settle::Map {
                name,
                at: Some((cell, pad)),
            },
            (_, later) => later,
        }
    }
}

pub(crate) enum Departure<S = String> {
    Cell { cell: S, pad: S },
    Map(Option<S>),
}

pub(crate) fn departure<'a, S: From<&'a str>>(event: &'a Event) -> Option<Departure<S>> {
    let Event::SmartFoxDebug { line } = event else {
        return None;
    };
    let (command, rest) = line
        .strip_prefix("[Sending - STR]: ")
        .unwrap_or(line)
        .strip_prefix("%xt%zm%")?
        .split_once('%')?;
    if !matches!(command, "moveToCell" | "cmd" | "house") {
        return None;
    }
    let mut fields = rest.trim_end().split('%');
    match (command, fields.next()?, fields.next()?, fields.next()?) {
        ("moveToCell", _room, cell, pad) => Some(Departure::Cell {
            cell: cell.into(),
            pad: pad.into(),
        }),
        ("cmd", _, "tfer", _) => Some(Departure::Map(
            fields.next().map(|map| player::split_room(map).0.into()),
        )),
        ("cmd", _, "goto", _) | ("house", ..) => Some(Departure::Map(None)),
        _ => None,
    }
}

fn sent_move(event: &Event) -> Option<Settle> {
    match departure::<&str>(event)? {
        Departure::Cell { cell, pad } => Some(Settle::At {
            cell: cell.into(),
            pad: pad.into(),
        }),
        Departure::Map(_) => None,
    }
}

fn own_move(loader: &impl Loader, next: Result<Event, Lagged>) -> Option<Settle> {
    let event = match next {
        Ok(event) if disconnected(&event) => return Some(Settle::Left),
        Ok(event) => event,
        Err(_) => {
            return Some(Settle::Map {
                name: String::new(),
                at: None,
            });
        }
    };
    if let Event::SmartFoxDebug { .. } = event {
        return sent_move(&event);
    }
    let mut moved = Vec::new();
    GameEventKind::MapJoined.read(&event, &LoaderIdentity(loader), &mut moved);
    GameEventKind::CellChanged.read(&event, &LoaderIdentity(loader), &mut moved);
    moved.into_iter().find_map(|event| match event {
        GameEvent::MapJoined { map } => Some(Settle::Map {
            name: map,
            at: None,
        }),
        GameEvent::CellChanged {
            is_self: true,
            cell,
            pad,
            ..
        } => Some(Settle::At { cell, pad }),
        _ => None,
    })
}

pub(super) fn left_cell(loader: &impl Loader, event: Event, here: &str) -> bool {
    match own_move(loader, Ok(event)) {
        Some(Settle::Left | Settle::Map { .. }) => true,
        Some(Settle::At { cell, .. }) => !cell.eq_ignore_ascii_case(here),
        None => false,
    }
}

fn shows(fields: &BTreeMap<String, Value>, settle: &Settle) -> bool {
    let (Some(Value::String(here)), Some(Value::String(label))) =
        (fields.get("cell"), fields.get("label"))
    else {
        return false;
    };
    if !label.eq_ignore_ascii_case(here) {
        return false;
    }
    let (cell, pad) = match settle {
        Settle::Left => return false,
        Settle::At { cell, pad } => (cell, pad),
        Settle::Map { name, at } => {
            if !name.is_empty()
                && !matches!(fields.get("map"), Some(Value::String(map)) if name.eq_ignore_ascii_case(map))
            {
                return false;
            }
            let Some((cell, pad)) = at else {
                return true;
            };
            (cell, pad)
        }
    };
    here.eq_ignore_ascii_case(cell)
        && matches!(fields.get("pad"), Some(Value::String(at)) if at.eq_ignore_ascii_case(pad))
}

fn location(w: &mira_protocol::World) -> Option<Location> {
    (!w.room.name.is_empty()).then(|| Location {
        map: w.room.map_name().into(),
        room: room_in(&w.room.name),
        house: None,
        cell: w.me.cell.clone(),
        pad: w.me.pad.clone(),
    })
}

async fn settled(loader: &impl Loader, settle: &Settle) -> Result<Option<Arrival>, BridgeError> {
    if let Some(s) = loader.session() {
        let joined = matches!(settle, Settle::Map { .. });
        let identity = player::identity(loader)?;
        return Ok(s.read(location).map(|location| Arrival {
            location,
            joined,
            identity,
        }));
    }

    let within = match settle {
        Settle::Left => return Ok(None),
        Settle::Map { .. } => LOAD_TIMEOUT,
        Settle::At { .. } => MOVE_TIMEOUT,
    };
    let mut last = Ok(Value::Null);
    poll(POLL, within, || {
        last = bridge::world::get_location(loader);
        let done = match &last {
            Ok(Value::Object(fields)) => shows(fields, settle),
            Err(BridgeError::Threw { .. } | BridgeError::NotReady(_)) => false,
            _ => true,
        };
        Ok(done.then_some(()))
    })
    .await?;
    // A refused move can time out with the previous cell still on screen.
    let value = last?;
    let Value::Object(fields) = &value else {
        return Ok(None);
    };
    Ok(Location::read(fields).map(|location| Arrival {
        location,
        identity: player::identity_of(&value),
        joined: matches!(settle, Settle::Map { .. }),
    }))
}

pub(crate) async fn track_location(
    loader: impl Loader,
    events: Subscription,
    report: impl Fn(Option<Arrival>),
) {
    let mut next = None;
    loop {
        let settle = match next.take() {
            Some(settle) => settle,
            None => match own_move(&loader, events.next().await) {
                Some(settle) => settle,
                None => continue,
            },
        };
        if matches!(settle, Settle::Left) {
            report(None);
            continue;
        }
        let outcome = {
            let settling = settled(&loader, &settle);
            tokio::pin!(settling);
            loop {
                tokio::select! {
                    biased;
                    event = events.next() => {
                        if let Some(later) = own_move(&loader, event) {
                            break Err(later);
                        }
                    }
                    read = &mut settling => break Ok(read),
                }
            }
        };
        match outcome {
            Ok(Ok(location)) => report(location),
            Ok(Err(error)) => tracing::debug!(%error, "couldn't read the player's location"),
            Err(later) => next = Some(settle.then(later)),
        }
    }
}

pub(crate) fn area_id(loader: &impl Loader) -> Result<f64, BridgeError> {
    bridge::world::get_area_id(loader)
}

pub(crate) fn room_number(loader: &impl Loader) -> Result<Option<u32>, BridgeError> {
    Ok(bridge::world::get_area_name(loader)?
        .as_deref()
        .and_then(room_in))
}

fn room_in(area: &str) -> Option<u32> {
    let (_, number) = area.rsplit_once('-')?;
    number.parse().ok()
}

pub(crate) fn monsters(
    loader: &impl Loader,
    cell: Option<&str>,
) -> Result<Vec<Monster>, BridgeError> {
    monster_candidates(loader, cell, None, None)
}

pub(super) fn monster_candidates(
    loader: &impl Loader,
    cell: Option<&str>,
    query: Option<&MonsterQuery>,
    first_here: Option<&str>,
) -> Result<Vec<Monster>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            let matches = || {
                w.room.monsters.iter().filter(|m| {
                    cell.is_none_or(|cell| same_name(&m.cell, cell))
                        && query.is_none_or(|q| q.matches(m))
                })
            };
            if let Some(here) = first_here
                && let Some(m) = hunt_target(matches().filter(|m| m.available), here, false)
            {
                return vec![m.clone()];
            }
            matches().cloned().collect()
        }));
    }

    let key = query.and_then(MonsterQuery::lookup_key);
    if query.is_some() && key.is_none() {
        return Ok(Vec::new());
    }
    // Ruffle replaces unpaired UTF-16 surrogates when a cell name reaches Rust.
    let scope = cell
        .map(str::trim)
        .filter(|name| !name.contains(char::REPLACEMENT_CHARACTER));
    #[expect(
        clippy::disallowed_methods,
        reason = "lists every monster in the requested scope"
    )]
    let mut monsters = rows(
        bridge::world::get_monsters(loader, scope, key, first_here)?,
        monster_from,
    );
    monsters.retain(|monster| cell.is_none_or(|cell| same_name(&monster.cell, cell)));
    Ok(monsters)
}

pub(crate) fn monster(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<Monster>, BridgeError> {
    find_monster(loader, query, false)
}

pub(crate) fn monster_here(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<Monster>, BridgeError> {
    find_monster(loader, query, true)
}

fn find_monster(
    loader: &impl Loader,
    query: &MonsterQuery,
    here: bool,
) -> Result<Option<Monster>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            w.room
                .monsters
                .iter()
                .filter(|m| query.matches(m) && (!here || same_name(&w.me.cell, &m.cell)))
                .min_by_key(|m| (!same_name(&w.me.cell, &m.cell), !m.available))
                .cloned()
        }));
    }

    let selector = match query {
        MonsterQuery::Name(name) => super::combat::selector("name", Value::String(name.key())),
        MonsterQuery::MonMapId { mon_map_id } => super::combat::monster_selector(*mon_map_id),
        MonsterQuery::InvalidMonMapId { .. } => return Ok(None),
    };
    Ok(monster_from(bridge::world::find_monster(
        loader, selector, here,
    )?))
}

pub(crate) fn monster_available(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<bool, BridgeError> {
    Ok(available_mon_map_id(loader, query)?.is_some())
}

pub(crate) fn available_mon_map_id(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<MonMapId>, BridgeError> {
    if loader.session().is_some() {
        return select_available(loader, None, std::slice::from_ref(query), |_| true);
    }

    let Some(first) = query.lookup_key() else {
        return Ok(None);
    };
    select_available(loader, Some(first), std::slice::from_ref(query), |_| true)
}

pub(crate) fn first_available_mon_map_id(
    loader: &impl Loader,
    queries: &[MonsterQuery],
    keep: impl Fn(MonMapId) -> bool,
) -> Result<Option<MonMapId>, BridgeError> {
    select_available(loader, None, queries, keep)
}

fn select_available(
    loader: &impl Loader,
    first: Option<Value>,
    queries: &[MonsterQuery],
    keep: impl Fn(MonMapId) -> bool,
) -> Result<Option<MonMapId>, BridgeError> {
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            queries.iter().find_map(|q| {
                w.room
                    .monsters
                    .iter()
                    .find(|m| {
                        m.available && m.cell == w.me.cell && q.matches(m) && keep(m.mon_map_id)
                    })
                    .map(|m| m.mon_map_id)
            })
        }));
    }

    if queries.is_empty() {
        return Ok(None);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "priority, counter filters and Unicode names need all candidates in one call"
    )]
    let rows = match bridge::world::get_available_monsters_here(loader, first)? {
        Value::Number(id) => return Ok(MonMapId::from_number(id).filter(|id| id.0 > 0)),
        Value::List(rows) => rows,
        _ => return Ok(None),
    };
    let here: Vec<_> = rows
        .into_iter()
        .filter_map(|row| {
            let Value::Object(mut fields) = row else {
                return None;
            };
            let Some(Value::Number(id)) = fields.remove("monMapId") else {
                return None;
            };
            let Some(Value::String(name)) = fields.remove("name") else {
                return None;
            };
            let id = MonMapId::from_number(id)?;
            (id.0 > 0).then_some((id, name))
        })
        .collect();
    Ok(queries.iter().find_map(|query| {
        here.iter()
            .find(|(id, name)| query.picks(*id, name) && keep(*id))
            .map(|(id, _)| *id)
    }))
}

pub(super) fn hunt_target<'a>(
    alive: impl Iterator<Item = &'a Monster>,
    here: &str,
    most_matches: bool,
) -> Option<&'a Monster> {
    let elsewhere = |monster: &Monster| !monster.cell.eq_ignore_ascii_case(here);
    if !most_matches {
        return alive.min_by_key(|monster| elsewhere(monster));
    }
    let alive: Vec<_> = alive.collect();
    let crowd = |cell: &str| {
        alive
            .iter()
            .filter(|monster| monster.cell.eq_ignore_ascii_case(cell))
            .count()
    };
    alive
        .iter()
        .copied()
        .min_by_key(|monster| (Reverse(crowd(&monster.cell)), elsewhere(monster)))
}

pub(crate) async fn monster_drops(
    loader: &impl Loader,
    replies: Packets<MonsterDropsPacket>,
    query: &MonsterQuery,
) -> Result<Option<Vec<Drop>>, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(None);
    }
    let Some(monster) = monster_here(loader, query)? else {
        return Ok(None);
    };
    replies.clear();
    if !loader.perform(
        |c| c.room("getMonsterDrops", &[&monster.mon_map_id.to_string()]),
        || bridge::world::request_monster_drops(loader, f64::from(monster.mon_map_id.0)),
    )? {
        return Ok(None);
    }
    Ok(replies
        .answer(DROPS_TIMEOUT, |packet| {
            (packet.mon_map_id == Some(monster.mon_map_id))
                .then(|| packet.items.iter().filter_map(DropItem::as_drop).collect())
        })
        .await)
}

pub(crate) async fn set_spawn_point(
    loader: &impl Loader,
    cell: Option<&str>,
    pad: Option<&str>,
) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    if let Some(s) = loader.session() {
        return Ok(s.act(|c| {
            let me = &c.world.me;
            c.spawn = Some((
                cell.unwrap_or(&me.cell).into(),
                pad.unwrap_or(&me.pad).into(),
            ));
            Ok(())
        }));
    }
    bridge::world::set_spawn_point(loader, cell, pad)?;
    Ok(true)
}

pub(crate) async fn get_map_item(loader: &impl Loader, item_id: i32) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? || !wait_for_action(loader, GameAction::GetMapItem).await? {
        return Ok(false);
    }
    if let Some(s) = loader.session() {
        return Ok(s.act(|c| c.room("getMapItem", &[&item_id.to_string()])));
    }
    bridge::world::get_map_item(loader, item_id)?;
    Ok(true)
}

pub(crate) async fn load_swf(loader: &impl Loader, swf: &str) -> Result<bool, BridgeError> {
    if loader.session().is_some() {
        return Ok(false);
    }

    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    bridge::world::load_swf(loader, swf)?;
    let loaded = arrive(loader, LOAD_TIMEOUT, |readiness| {
        Ok((readiness == Readiness::Ready).then_some(true))
    })
    .await?;
    if tracing::enabled!(tracing::Level::DEBUG) {
        tracing::debug!(swf, loaded, state = %cell_state(loader), "loadSwf finished waiting");
    }
    Ok(loaded)
}

pub(crate) async fn reload(loader: &impl Loader) -> Result<bool, BridgeError> {
    if loader.session().is_some() {
        return Ok(false);
    }

    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    bridge::world::reload(loader)?;
    map_loaded(loader).await
}

async fn map_loaded(loader: &impl Loader) -> Result<bool, BridgeError> {
    arrive(loader, LOAD_TIMEOUT, |readiness| {
        if readiness != Readiness::Ready {
            return Ok(None);
        }
        let cell = bridge::player::get_cell(loader)?.unwrap_or_default();
        Ok(bridge::world::is_cell_ready(loader, &cell, None)?.then_some(true))
    })
    .await
}

pub(crate) fn monster_from(value: Value) -> Option<Monster> {
    let mut row = row(value)?;
    let auras = row
        .0
        .remove("auras")
        .map_or_else(Vec::new, auras::from_rows);
    let number = |key: &str| row.number(key).unwrap_or_default();
    Some(Monster {
        mon_map_id: MonMapId(row.positive("monMapId")?),
        monster_id: MonsterId(row.integer("monsterId").unwrap_or_default()),
        name: row.text("name"),
        race: row.text("race"),
        cell: row.text("cell"),
        hp: number("hp"),
        max_hp: number("maxHp"),
        level: number("level"),
        state: State::from_game(number("state") as i32),
        auras,
        available: row.flag("available"),
        aggressive: row.flag("aggressive"),
    })
}

#[derive(Deserialize)]
pub(crate) struct EventPacket {
    pub(crate) args: EventArgs,
}

#[derive(Deserialize)]
pub(crate) struct EventArgs {
    #[serde(rename = "zoneSet", default)]
    pub(crate) zone_set: String,
}

impl Packet for EventPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "event";
}

#[derive(Deserialize)]
pub(crate) struct RespawnMonLine {
    _cmd: serde::de::IgnoredAny,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "id_list")]
    pub(crate) ids: Vec<MonMapId>,
}

impl Packet for RespawnMonLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "respawnMon";
}

#[derive(Deserialize)]
pub(crate) struct MonsterStateLine {
    _cmd: serde::de::IgnoredAny,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "packet_mon_map_id")]
    pub(crate) id: Option<MonMapId>,
    _state: serde::de::IgnoredAny,
}

impl Packet for MonsterStateLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "mtls";
}

#[derive(Deserialize)]
pub(crate) struct MonsterStatePacket {
    #[serde(default, deserialize_with = "packet_mon_map_id")]
    pub(crate) id: Option<MonMapId>,
}

impl Packet for MonsterStatePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "mtls";
}

fn packet_mon_map_id<'de, D: Deserializer<'de>>(input: D) -> Result<Option<MonMapId>, D::Error> {
    Ok(wire::integer(input)?.map(MonMapId))
}

fn id_list<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<MonMapId>, D::Error> {
    let ids = match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(ids) => ids,
        serde_json::Value::Number(id) => id.to_string(),
        _ => String::new(),
    };
    Ok(ids
        .split(',')
        .filter_map(|id| id.trim().parse().ok().map(MonMapId))
        .collect())
}

#[derive(Deserialize)]
pub(crate) struct MonsterDropsPacket {
    #[serde(rename = "MonMapID", default, deserialize_with = "packet_mon_map_id")]
    mon_map_id: Option<MonMapId>,
    #[serde(default, deserialize_with = "wire::values")]
    items: Vec<DropItem>,
}

impl Packet for MonsterDropsPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "monsterDrops";
}

#[derive(Deserialize)]
struct DropItem {
    #[serde(rename = "ItemID", default, deserialize_with = "wire::integer")]
    item_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "wire::text")]
    name: String,
    #[serde(rename = "iQty", default, deserialize_with = "wire::integer")]
    quantity: Option<i32>,
    #[serde(rename = "bVaryQty", default, deserialize_with = "wire::flag")]
    varies: bool,
    #[serde(rename = "iRate", default, deserialize_with = "wire::number")]
    rate: Option<f64>,
    #[serde(rename = "iRateBoosted", default, deserialize_with = "wire::number")]
    boosted_rate: Option<f64>,
    #[serde(rename = "bEventDrop", default, deserialize_with = "wire::flag")]
    event_drop: bool,
    #[serde(rename = "bQuestGated", default, deserialize_with = "wire::flag")]
    quest_gated: bool,
    #[serde(rename = "questGated", default, deserialize_with = "names")]
    gating_quests: Vec<String>,
    #[serde(rename = "questObjective", default, deserialize_with = "names")]
    objective_of: Vec<String>,
    #[serde(rename = "iRty", default, deserialize_with = "wire::integer")]
    rarity: Option<i32>,
    #[serde(rename = "iStk", default, deserialize_with = "wire::integer")]
    max_stack: Option<i32>,
    #[serde(rename = "sReqQuests", default, deserialize_with = "wire::text")]
    required_quests: String,
    #[serde(rename = "sType", default, deserialize_with = "wire::text")]
    category: String,
    #[serde(rename = "bUpg", default, deserialize_with = "wire::flag")]
    member: bool,
    #[serde(rename = "bCoins", default, deserialize_with = "wire::flag")]
    coins: bool,
}

fn names<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::Array(names) => names
            .into_iter()
            .filter_map(|name| match name {
                serde_json::Value::String(name) if !name.trim().is_empty() => Some(name),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    })
}

impl DropItem {
    fn as_drop(&self) -> Option<Drop> {
        let item_id = self.item_id.filter(|id| *id > 0)?;
        let quantity = self.quantity.unwrap_or(1);
        let divisor = if self.varies {
            f64::from(quantity.max(1))
        } else {
            1.0
        };
        let mut required_quest_ids: Vec<i64> = Vec::new();
        for part in self.required_quests.split(',') {
            if let Ok(id) = part.trim().parse::<i64>()
                && id > 0
                && !required_quest_ids.contains(&id)
            {
                required_quest_ids.push(id);
            }
        }
        Some(Drop {
            item_id,
            name: self.name.clone(),
            quantity,
            rate: self.rate.map(|rate| (rate / divisor).min(100.0)),
            boosted_rate: self.boosted_rate.map(|rate| (rate / divisor).min(100.0)),
            event_drop: self.event_drop,
            quest_gated: self.quest_gated
                || !self.gating_quests.is_empty()
                || !required_quest_ids.is_empty(),
            required_quest_ids,
            category: self.category.clone(),
            member: self.member,
            coins: self.coins,
            rarity: self.rarity.filter(|rarity| *rarity > 0),
            max_stack: self.max_stack.filter(|stack| *stack > 0),
            varies: self.varies,
            gating_quests: self.gating_quests.clone(),
            objective_of: self.objective_of.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;
    use tokio::task::LocalSet;

    use super::*;
    use crate::{
        bridge::{Event, Events},
        domain::testing::{FakeLoader, debug_logs, readiness, value},
    };

    const LAIR: [(f64, &str, &str, f64, bool); 4] = [
        (1.0, "Frogzard", "r2", 1.0, true),
        (2.0, "Frogzard", "r2", 0.0, false),
        (3.0, "Slime", "r3", 1.0, true),
        (f64::NAN, "Broken", "r2", 1.0, true),
    ];

    fn monster_row(mon_map_id: f64, name: &str, cell: &str, state: f64, available: bool) -> Value {
        Value::Object(
            [
                ("monMapId", Value::Number(mon_map_id)),
                ("monsterId", Value::Number(mon_map_id + 100.0)),
                ("name", Value::String(name.into())),
                ("race", Value::String("Beast".into())),
                ("cell", Value::String(cell.into())),
                ("hp", Value::Number(if state == 0.0 { 0.0 } else { 900.0 })),
                ("maxHp", Value::Number(1000.0)),
                ("level", Value::Number(12.0)),
                ("state", Value::Number(state)),
                ("available", Value::Bool(available)),
                ("aggressive", Value::Bool(mon_map_id == 1.0)),
                (
                    "auras",
                    Value::List(if mon_map_id == 1.0 {
                        vec![Value::Object(
                            [("name".to_owned(), Value::String("Burn".into()))].into(),
                        )]
                    } else {
                        Vec::new()
                    }),
                ),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        )
    }

    struct Scene {
        cell: &'static str,
        area: Option<&'static str>,
        room: Option<f64>,
        loading: u32,
        loads: u32,
        old_cell_survives: bool,
        drop_requests: Vec<f64>,
    }

    fn scene(
        scene: Scene,
        events: Rc<Events>,
        replies: Vec<serde_json::Value>,
    ) -> (FakeLoader, Rc<RefCell<Scene>>) {
        let scene = Rc::new(RefCell::new(scene));
        let state = scene.clone();
        let loader = FakeLoader::new(move |callback, args| {
            let mut scene = state.borrow_mut();
            Ok(match callback {
                "auth.isLoggedIn" => Value::Bool(true),
                "player.getReadiness" => {
                    let loaded = scene.loading == 0;
                    scene.loading = scene.loading.saturating_sub(1);
                    readiness(true, loaded, loaded)
                }
                "world.isCellReady" => Value::Bool(scene.loading == 0 && scene.old_cell_survives),
                "player.getCell" => Value::String(scene.cell.into()),
                "world.findMonster" => {
                    let [Value::Object(selector), Value::Bool(here)] = args else {
                        panic!("{args:?}")
                    };
                    LAIR.into_iter()
                        .filter(|(id, name, cell, ..)| {
                            (!here || *cell == scene.cell)
                                && match selector.get("name") {
                                    Some(Value::String(wanted)) => {
                                        wanted == "*" || name.eq_ignore_ascii_case(wanted)
                                    }
                                    _ => selector.get("monsterMapId") == Some(&Value::Number(*id)),
                                }
                        })
                        .min_by_key(|(_, _, cell, ..)| *cell != scene.cell)
                        .map_or(Value::Null, |(id, name, cell, state, available)| {
                            monster_row(id, name, cell, state, available)
                        })
                }
                "world.getMonsters" => Value::List(
                    LAIR.into_iter()
                        .filter(|(_, _, cell, ..)| match args {
                            [Value::Null, ..] => true,
                            [Value::String(wanted), ..] => cell.eq_ignore_ascii_case(wanted),
                            _ => panic!("unexpected monster scope {args:?}"),
                        })
                        .map(|(id, name, cell, state, available)| {
                            monster_row(id, name, cell, state, available)
                        })
                        .collect(),
                ),
                "world.getAvailableMonstersHere" => Value::List(
                    LAIR.into_iter()
                        .filter(|(_, _, cell, _, available)| *available && *cell == scene.cell)
                        .map(|(id, name, ..)| {
                            Value::Object(
                                [
                                    ("monMapId".to_owned(), Value::Number(id)),
                                    ("name".to_owned(), Value::String(name.into())),
                                ]
                                .into(),
                            )
                        })
                        .collect(),
                ),
                "world.getAreaName" => scene
                    .area
                    .map_or(Value::Null, |area| Value::String(area.into())),
                "world.getAreaId" => Value::Number(scene.room.unwrap_or_default()),
                "world.requestMonsterDrops" => {
                    let [Value::Number(id)] = args else {
                        panic!("requestMonsterDrops needs an id: {args:?}");
                    };
                    scene.drop_requests.push(*id);
                    let events = events.clone();
                    let replies = replies.clone();
                    tokio::task::spawn_local(async move {
                        for reply in replies {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            events.publish(&Event::ExtensionResponse {
                                packet: reply.to_string().into(),
                            });
                        }
                    });
                    Value::Bool(true)
                }
                "world.loadSwf" | "world.reload" => {
                    scene.loads += 1;
                    scene.loading = 3;
                    Value::Undefined
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, scene)
    }

    fn quiet(cell: &'static str) -> Scene {
        Scene {
            cell,
            area: None,
            room: None,
            loading: 0,
            loads: 0,
            old_cell_survives: true,
            drop_requests: Vec::new(),
        }
    }

    fn drops_reply(mon_map_id: f64) -> serde_json::Value {
        json!({ "type": "json", "dataObj": {
            "cmd": "monsterDrops",
            "MonMapID": mon_map_id,
            "items": {
                "11": { "ItemID": 11, "sName": "Frogzard Scale", "iQty": 4, "bVaryQty": true,
                        "iRate": 200, "iRateBoosted": "300", "sReqQuests": "7, 3,7,x,0",
                        "sType": "Resource", "bUpg": 1, "bCoins": "0", "iRty": 16, "iStk": 100,
                        "questGated": ["Spin the Wheel"], "questObjective": ["Bounty Hunter"] },
                "12": { "ItemID": 12, "sName": "Frog Hat", "iQty": 1, "iRate": 2.5,
                        "bEventDrop": 1, "questGated": [] },
                "13": { "ItemID": 0 }
            }
        }})
    }

    #[test]
    fn monsters_cover_the_whole_map_and_filter_by_cell() {
        let (game, _) = scene(quiet("r2"), Rc::default(), Vec::new());
        let mut scopes = [Value::Null, Value::String("R2".into())].into_iter();
        let loader = FakeLoader::new(move |callback, args| {
            assert_eq!(args, [scopes.next().unwrap(), Value::Null, Value::Null]);
            game.call(callback, args.to_vec())
        });
        let all = monsters(&loader, None).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(loader.calls(), ["world.getMonsters"]);
        assert_eq!(monsters(&loader, Some("R2")).unwrap(), all[..2]);
        assert_eq!(loader.calls(), ["world.getMonsters", "world.getMonsters"]);
        assert_eq!(
            serde_json::to_value(&all[0]).unwrap(),
            json!({ "monMapId": 1, "monsterId": 101, "name": "Frogzard", "race": "Beast",
                    "cell": "r2", "hp": 900.0, "maxHp": 1000.0, "level": 12.0, "state": "idle",
                    "aggressive": true,
                    "auras": [{ "name": "Burn", "value": null, "stack": 1,
                                "category": null, "icon": null, "persistent": false,
                                "duration": 0.0, "expiresAt": null }] })
        );
        assert_eq!(
            serde_json::to_value(&all[1]).unwrap()["state"],
            json!("dead")
        );
        assert_eq!(serde_json::to_value(&all[1]).unwrap()["auras"], json!([]));
    }

    #[test]
    fn monster_rows_require_a_positive_map_id_and_default_missing_monster_ids() {
        let row = monster_from(value(json!({ "monMapId": 7, "monsterId": 2045 }))).unwrap();
        assert_eq!(row.mon_map_id, MonMapId(7));
        assert_eq!(row.monster_id, MonsterId(2045));
        assert!(monster_from(value(json!({ "monsterId": 7 }))).is_none());
        for id in [0.0, -1.0, 1.5, 2147483648.0, f64::INFINITY] {
            assert!(monster_from(monster_row(id, "Broken", "r2", 1.0, true)).is_none());
        }
        for row in [
            json!({"monMapId": 1}),
            json!({"monMapId": 1, "monsterId": 1.5}),
            json!({"monMapId": 1, "monsterId": 1e20}),
        ] {
            assert_eq!(monster_from(value(row)).unwrap().monster_id, MonsterId(0));
        }
    }

    #[test]
    fn monster_names_match_accents_and_trim_the_wildcard() {
        let id = MonMapId(1);
        let query = MonsterQuery::Name(" ZHENZHU SHÉ ".into());
        assert!(query.picks(id, " Zhenzhu Shé\t"));
        assert!(!query.picks(id, "Zhenzhu She"));
        assert!(MonsterQuery::Name(" * ".into()).picks(id, "Mula Sem Cabeça"));
    }

    #[test]
    fn single_targets_request_only_the_first_available_map_id() {
        for (query, expected) in [
            (MonsterQuery::Name("  RAT ".into()), json!("rat")),
            (MonsterQuery::Name(" * ".into()), json!("*")),
            (
                MonsterQuery::MonMapId {
                    mon_map_id: MonMapId(3),
                },
                json!(3.0),
            ),
        ] {
            let loader = FakeLoader::new(move |callback, args| {
                assert_eq!(callback, "world.getAvailableMonstersHere");
                assert_eq!(args, &[value(expected.clone())]);
                Ok(Value::Number(3.0))
            });
            assert_eq!(available_mon_map_id(&loader, &query), Ok(Some(MonMapId(3))));
            assert_eq!(loader.total_calls(), 1);
        }
    }

    #[test]
    fn numeric_selectors_match_only_whole_map_ids() {
        let (loader, _) = scene(quiet("r2"), Rc::default(), Vec::new());
        for id in [1.0, 1.5, 1e20, -1.2, 2147483648.0, -2147483649.0] {
            let selector = json!({ "monMapId": id });
            let query: MonsterQuery = serde_json::from_value(selector).unwrap();
            let written = serde_json::to_value(&query).unwrap();
            assert_eq!(written["monMapId"].as_f64(), Some(id));
            assert_eq!(monster(&loader, &query).unwrap().is_some(), id == 1.0);
            assert_eq!(monster_available(&loader, &query).unwrap(), id == 1.0);
        }
    }

    #[test]
    fn wildcard_prefers_a_local_monster_over_an_earlier_match() {
        let (loader, _) = scene(quiet("r3"), Rc::default(), Vec::new());
        let nearest = monster(&loader, &MonsterQuery::Name("*".into())).unwrap();
        assert_eq!(nearest.map(|monster| monster.mon_map_id), Some(MonMapId(3)));
        assert_eq!(loader.calls(), ["world.findMonster"]);
    }

    #[test]
    fn queries_search_the_whole_map() {
        let (loader, _) = scene(quiet("r2"), Rc::default(), Vec::new());
        let id = |query: MonsterQuery| {
            monster(&loader, &query)
                .unwrap()
                .map(|monster| monster.mon_map_id)
        };
        assert_eq!(
            id(MonsterQuery::Name("  FROGZARD ".into())),
            Some(MonMapId(1))
        );
        assert_eq!(id(MonsterQuery::Name("*".into())), Some(MonMapId(1)));
        assert_eq!(
            id(MonsterQuery::MonMapId {
                mon_map_id: MonMapId(2)
            }),
            Some(MonMapId(2))
        );
        assert_eq!(
            id(MonsterQuery::MonMapId {
                mon_map_id: MonMapId(3)
            }),
            Some(MonMapId(3))
        );
        assert_eq!(id(MonsterQuery::Name("Slime".into())), Some(MonMapId(3)));
        assert_eq!(id(MonsterQuery::Name("Goblin".into())), None);
        let slime = MonsterQuery::Name("Slime".into());
        assert_eq!(crate::domain::taunt::sight(&loader, &slime).unwrap(), None);
        assert_eq!(loader.calls(), ["world.findMonster"; 7]);
        let available = |query: MonsterQuery| monster_available(&loader, &query).unwrap();
        let calls = loader.total_calls();
        assert!(available(MonsterQuery::Name("frogzard".into())));
        assert_eq!(loader.total_calls() - calls, 1);
        assert!(!available(MonsterQuery::MonMapId {
            mon_map_id: MonMapId(2)
        }));
        assert!(!available(MonsterQuery::Name("Slime".into())));
    }

    #[test]
    fn the_room_number_and_area_id_come_from_the_current_area() {
        for (area, expected) in [
            (Some("battleon-1234"), Some(1234)),
            (Some("battleon"), None),
            (Some("ultradage:7"), None),
            (None, None),
        ] {
            let (loader, _) = scene(
                Scene {
                    area,
                    ..quiet("Enter")
                },
                Rc::default(),
                Vec::new(),
            );
            assert_eq!(room_number(&loader).unwrap(), expected, "{area:?}");
        }
        let (loader, _) = scene(
            Scene {
                room: Some(42.0),
                ..quiet("Enter")
            },
            Rc::default(),
            Vec::new(),
        );
        assert_eq!(area_id(&loader).unwrap(), 42.0);
    }

    #[test]
    fn a_departure_is_a_cell_move_or_a_map_transfer_the_client_sends() {
        let line = |line: &str| Event::SmartFoxDebug { line: line.into() };
        let leaves = |packet: &str| match departure::<&str>(&line(&format!(
            "[Sending - STR]: {packet}\n"
        ))) {
            Some(Departure::Cell { cell, pad }) => format!("{cell} {pad}"),
            Some(Departure::Map(_)) => "map".into(),
            None => "stays".into(),
        };
        assert_eq!(leaves("%xt%zm%moveToCell%1%r2%Left%"), "r2 Left");
        assert_eq!(leaves("%xt%zm%moveToCell%1%r2%Left"), "r2 Left");
        assert_eq!(
            leaves("%xt%zm%cmd%1%tfer%player1%yulgar%Enter%Spawn%"),
            "map"
        );
        assert_eq!(leaves("%xt%zm%cmd%1%goto%player2%"), "map");
        assert_eq!(leaves("%xt%zm%house%1%player1%"), "map");
        assert_eq!(leaves("%xt%zm%cmd%1%uopref%bGoto%true%"), "stays");
        assert_eq!(leaves("%xt%zm%mv%1%223%446%10%"), "stays");
        let received = line("[ RECEIVED ]: %xt%moveToCell%-1%r2%Left%, (len: 28)");
        assert!(departure::<&str>(&received).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn the_location_follows_your_own_moves_until_the_connection_drops() {
        let at = |map: &str, cell: &str, pad: &str| {
            json!({
                "map": map, "area": format!("{map}-1234"), "cell": cell, "pad": pad, "label": cell,
                "strUsername": "player1", "intLevel": "40", "strClassName": " Mage ",
                "guild": { "Name": "Guild One" }
            })
        };
        let place = Rc::new(RefCell::new(at("battleon", "Enter", "Spawn")));
        let current = place.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "flash.getGameObjectS" => Value::String(json!("player1").to_string()),
                "world.getLocation" => value(current.borrow().clone()),
                other => panic!("unexpected call {other}"),
            })
        }));
        let events = Rc::new(Events::default());
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = reports.clone();
        LocalSet::new()
            .run_until(async {
                tokio::task::spawn_local(track_location(
                    loader.clone(),
                    events.subscribe(moves),
                    move |arrival| seen.borrow_mut().push(arrival),
                ));
                let settle = || tokio::time::sleep(Duration::from_millis(150));
                let publish = |packet: serde_json::Value| {
                    events.publish(&Event::ExtensionResponse {
                        packet: packet.to_string().into(),
                    });
                    settle()
                };
                let send = |cell: &str, pad: &str| {
                    events.publish(&Event::SmartFoxDebug {
                        line: format!(
                            "[Sending - STR]: %xt%zm%moveToCell%1%{cell}%{pad}%, (len: 32)"
                        ),
                    });
                };
                let moved = |name: &str, cell: &str, pad: &str| {
                    json!({ "type": "str", "dataObj": ["uotls", "-1", name, format!("strFrame:{cell},strPad:{pad}")] })
                };
                let battleon = |cell: &str, pad: &str, level| {
                    Some(Arrival {
                        location: Location {
                            map: "battleon".into(),
                            room: Some(1234),
                            house: None,
                            cell: cell.into(),
                            pad: pad.into(),
                        },
                        identity: Some(player::Identity {
                            name: "player1".into(),
                            level: Some(level),
                            class: Some("Mage".into()),
                            guild: Some("Guild One".into()),
                        }),
                        joined: false,
                    })
                };

                publish(moved("player2", "r2", "Left")).await;
                assert_eq!(*reports.borrow(), []);

                *place.borrow_mut() = at("battleon", "r2", "Left");
                publish(moved("player1", "r2", "Left")).await;
                assert_eq!(*reports.borrow(), [battleon("r2", "Left", 40)]);

                *place.borrow_mut() = at("battleon", "Enter", "Right");
                place.borrow_mut()["label"] = json!("r2");
                send("Enter", "Right");
                settle().await;
                assert_eq!(reports.borrow().len(), 1);
                place.borrow_mut()["label"] = json!(null);
                settle().await;
                assert_eq!(reports.borrow().len(), 1);
                place.borrow_mut()["label"] = json!("ENTER");
                settle().await;
                assert_eq!(reports.borrow().last(), Some(&battleon("Enter", "Right", 40)));

                for level in 41..=43 {
                    let start = loader.total_calls();
                    send("r3", "Left");
                    *place.borrow_mut() = at("battleon", "r3", "Left");
                    place.borrow_mut()["intLevel"] = json!(level);
                    settle().await;
                    assert_eq!(reports.borrow().last(), Some(&battleon("r3", "Left", level)));
                    assert_eq!(loader.total_calls() - start, 1);
                }

                let start = loader.total_calls();
                send("r2", "Spawn");
                send("r3", "Left");
                *place.borrow_mut() = at("battleon", "r3", "Left");
                settle().await;
                assert_eq!(reports.borrow().last(), Some(&battleon("r3", "Left", 40)));
                assert_eq!(loader.total_calls() - start, 1);

                *place.borrow_mut() = at("house", "Enter", "Spawn");
                place.borrow_mut()["house"] = json!("Player Two");
                place.borrow_mut()["guild"] = json!(null);
                publish(json!({ "type": "json", "dataObj": { "cmd": "moveToArea", "strMapName": "house" } }))
                    .await;
                {
                    let reports = reports.borrow();
                    let arrival = reports.last().unwrap().as_ref().unwrap();
                    assert!(arrival.joined);
                    assert_eq!(arrival.location.map, "house");
                    assert_eq!(arrival.location.house.as_deref(), Some("Player Two"));
                    assert_eq!(arrival.identity.as_ref().unwrap().guild, None);
                }

                let before = reports.borrow().len();
                *place.borrow_mut() = at("house", "Boss", "Left");
                let loading = publish(json!({ "type": "json", "dataObj": { "cmd": "moveToArea", "strMapName": "dage" } }));
                send("Boss", "Left");
                loading.await;
                assert_eq!(reports.borrow().len(), before);
                *place.borrow_mut() = at("dage", "Enter", "Spawn");
                settle().await;
                assert_eq!(reports.borrow().len(), before);
                *place.borrow_mut() = at("dage", "Boss", "Left");
                settle().await;
                {
                    let reports = reports.borrow();
                    let arrival = reports.last().unwrap().as_ref().unwrap();
                    assert!(arrival.joined);
                    assert_eq!(arrival.location.cell, "Boss");
                }

                send("Enter", "Left");
                settle().await;
                let start = loader.total_calls();
                events.publish(&Event::Connection {
                    status: "OnConnectionLost".into(),
                });
                settle().await;
                assert_eq!(reports.borrow().last(), Some(&None));
                tokio::time::sleep(MOVE_TIMEOUT).await;
                assert_eq!(loader.total_calls(), start);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn location_probes_retry_until_the_requested_pad_is_visible_or_the_player_leaves() {
        let target = Settle::At {
            cell: "r3".into(),
            pad: "Left".into(),
        };
        let mut replies = [
            Err(BridgeError::NotReady("world.getLocation")),
            Ok(value(json!({}))),
            Ok(value(
                json!({"map":"battleon","cell":"r3","label":"r3","pad":"Right"}),
            )),
            Ok(value(
                json!({"map":"battleon","cell":"R3","label":"r3","pad":"LEFT"}),
            )),
            Ok(Value::Null),
        ]
        .into_iter();
        let loader = FakeLoader::new(move |_, _| replies.next().unwrap());
        let at = settled(&loader, &target).await.unwrap().unwrap();
        assert_eq!(at.location.pad, "LEFT");
        assert_eq!(at.identity, None);
        assert_eq!(loader.total_calls(), 4);
        assert_eq!(settled(&loader, &target).await.unwrap(), None);
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_move_reports_the_actual_cell_without_an_extra_read_at_timeout() {
        let loader = FakeLoader::new(|_, _| {
            Ok(value(json!({
                "map":"battleon", "cell":"Enter", "label":"Enter", "pad":"Spawn"
            })))
        });
        let target = Settle::At {
            cell: "r3".into(),
            pad: "Left".into(),
        };
        let at = settled(&loader, &target).await.unwrap().unwrap();
        assert_eq!(at.location.cell, "Enter");
        assert_eq!(
            loader.total_calls(),
            1 + (MOVE_TIMEOUT.as_millis() / POLL.as_millis()) as usize
        );
    }

    #[tokio::test(start_paused = true)]
    async fn jump_choices_reject_stale_maps_and_cells_and_refresh_only_pads_inside_a_map() {
        let here = Location {
            map: "battleon".into(),
            room: Some(1234),
            house: None,
            cell: "r3".into(),
            pad: "Left".into(),
        };
        let mut replies = [
            json!({"map":"dage","area":"dage-1234","cell":"r3","cells":["Boss"],"pads":[]}),
            json!({"map":"battleon","area":"battleon-1234","cell":"r2","cells":["r2"],"pads":["Right"]}),
            json!({"map":"battleon","area":"battleon-1234","cell":"r3","cells":["r2","r3"],"pads":["Left"]}),
            json!({"map":"battleon","area":"battleon-1234","cell":"r2","pads":["Spawn"]}),
            json!(null),
        ].into_iter();
        let loader = FakeLoader::new(move |callback, args| {
            assert_eq!(callback, "world.getJumpChoices");
            let reply = replies.next().unwrap();
            assert_eq!(args, [Value::Bool(reply.get("cells").is_some())]);
            Ok(value(reply))
        });
        let choices = jump_choices(&loader, &here, true).await.unwrap().unwrap();
        assert_eq!(choices.cells.unwrap(), ["r2", "r3"]);
        assert_eq!(choices.pads, ["Left"]);
        assert_eq!(loader.total_calls(), 3);
        let there = Location {
            cell: "r2".into(),
            ..here
        };
        let choices = jump_choices(&loader, &there, false).await.unwrap().unwrap();
        assert_eq!(choices.cells, None);
        assert_eq!(choices.pads, ["Spawn"]);
        assert_eq!(loader.total_calls(), 4);
        assert_eq!(jump_choices(&loader, &there, false).await.unwrap(), None);
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn monster_drops_wait_for_that_monsters_reply() {
        LocalSet::new()
            .run_until(async {
                let events = Rc::new(Events::default());
                let (loader, _) = scene(
                    quiet("r2"),
                    events.clone(),
                    vec![drops_reply(9.0), drops_reply(1.0)],
                );
                let replies = Packets::subscribe(|wants| events.subscribe(wants));
                events.publish(&Event::ExtensionResponse {
                    packet:
                        json!({ "type": "json", "dataObj": { "cmd": "monsterDrops", "MonMapID": 1, "items": {} } })
                            .to_string().into(),
                });
                let drops = monster_drops(&loader, replies, &MonsterQuery::Name("Frogzard".into()))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    serde_json::to_value(&drops).unwrap(),
                    json!([
                        { "itemId": 11, "name": "Frogzard Scale", "quantity": 4, "rate": 50.0,
                          "boostedRate": 75.0, "eventDrop": false, "questGated": true,
                          "requiredQuestIds": [7, 3] },
                        { "itemId": 12, "name": "Frog Hat", "quantity": 1, "rate": 2.5,
                          "boostedRate": null, "eventDrop": true, "questGated": false,
                          "requiredQuestIds": [] },
                    ])
                );
                assert_eq!(
                    drops
                        .iter()
                        .map(|drop| (drop.category.as_str(), drop.member, drop.coins))
                        .collect::<Vec<_>>(),
                    [("Resource", true, false), ("", false, false)]
                );
                assert_eq!(
                    drops
                        .iter()
                        .map(|drop| (
                            drop.rarity,
                            drop.max_stack,
                            drop.varies,
                            drop.gating_quests.clone(),
                            drop.objective_of.clone()
                        ))
                        .collect::<Vec<_>>(),
                    [
                        (
                            Some(16),
                            Some(100),
                            true,
                            vec!["Spin the Wheel".to_owned()],
                            vec!["Bounty Hunter".to_owned()]
                        ),
                        (None, None, false, Vec::new(), Vec::new()),
                    ]
                );

                let (loader, scene) = scene(quiet("r2"), events.clone(), Vec::new());
                let slime = MonsterQuery::Name("Slime".into());
                let frogzard = MonsterQuery::Name("Frogzard".into());
                let missing = monster_drops(
                    &loader,
                    Packets::subscribe(|wants| events.subscribe(wants)),
                    &slime,
                )
                .await;
                assert_eq!(missing.unwrap(), None);
                let unanswered = monster_drops(
                    &loader,
                    Packets::subscribe(|wants| events.subscribe(wants)),
                    &frogzard,
                )
                .await;
                assert_eq!(unanswered.unwrap(), None);
                assert_eq!(scene.borrow().drop_requests, [1.0]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn reloading_waits_until_the_map_and_cell_are_ready_again() {
        let (loader, scene) = scene(quiet("Enter"), Rc::default(), Vec::new());
        assert_eq!(reload(&loader).await, Ok(true));
        let scene = scene.borrow();
        assert_eq!((scene.loads, scene.loading), (1, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn loading_a_swf_waits_for_the_new_map_not_the_old_cell() {
        let (loader, scene) = scene(
            Scene {
                old_cell_survives: false,
                ..quiet("Enter")
            },
            Rc::default(),
            Vec::new(),
        );
        assert_eq!(
            load_swf(&loader, "ChiralValley/town-Mobius-21Feb14.swf").await,
            Ok(true)
        );
        let scene = scene.borrow();
        assert_eq!((scene.loads, scene.loading), (1, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_diagnostic_never_changes_a_failed_loads_result() {
        let _debug = debug_logs();
        let loaded = Rc::new(std::cell::Cell::new(true));
        let state = loaded.clone();
        let loader = FakeLoader::new(move |callback, _| match callback {
            "auth.isLoggedIn" => Ok(Value::Bool(true)),
            "player.getReadiness" => Ok(readiness(true, state.get(), state.get())),
            "world.loadSwf" => {
                state.set(false);
                Ok(Value::Undefined)
            }
            "flash.getGameObject" | "flash.isNull" => Err(BridgeError::Threw {
                callback,
                message: "the map is null".into(),
            }),
            other => panic!("unexpected call {other}"),
        });
        assert_eq!(load_swf(&loader, "missing.swf").await, Ok(false));
        assert!(loader.count("flash.getGameObject") > 0);
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn monster_rows_cross_the_bridge_only_for_the_requested_cell() {
        use crate::bridge::{from_json, tests::as3_fixture, to_json};

        let (_player, bridge) = as3_fixture("as3/tests/reads", "target/monsters.swf");
        let world = serde_json::json!({"monsters": [
            {"objData": {}, "dataLeaf": {"MonMapID": 1, "strFrame": "Éa"}},
            null, {"objData": {}}, {"dataLeaf": {"MonMapID": 2}},
            {"objData": {}, "dataLeaf": {"MonMapID": 3, "strFrame": "éA"}},
            {"objData": {}, "dataLeaf": {"MonMapID": 4}},
            {"objData": {}, "dataLeaf": {"MonMapID": 5, "strFrame": "ÉA"}},
            {"objData": {}, "dataLeaf": {"MonMapID": 6, "strFrame": ""}},
            {"objData": {}, "dataLeaf": {"MonMapID": 7, "strFrame": "r1 "}}
        ]});
        bridge.call("setWorld", vec![from_json(world)]).unwrap();
        let ids = |cell| {
            #[expect(
                clippy::disallowed_methods,
                reason = "verifies which rows cross the bridge"
            )]
            let rows = to_json(bridge::world::get_monsters(&bridge, cell, None, None).unwrap());
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row["monMapId"].as_f64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None), [1.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(ids(Some("R1")), [7.0]);
        assert_eq!(ids(Some("")), [4.0, 6.0]);
        assert!(ids(Some("É")).is_empty());

        let matches = |cell| {
            monsters(&bridge, Some(cell))
                .unwrap()
                .into_iter()
                .map(|monster| monster.mon_map_id)
                .collect::<Vec<_>>()
        };
        for cell in ["ÉA", "éa"] {
            assert_eq!(matches(cell), [MonMapId(1), MonMapId(3), MonMapId(5)]);
        }
        for cell in ["R1", "r1 ", " r1"] {
            assert_eq!(matches(cell), [MonMapId(7)]);
        }

        bridge
            .call("setCellCodeUnit", vec![Value::Number(f64::from(0xd800))])
            .unwrap();
        assert_eq!(matches("\u{fffd}"), [MonMapId(1)]);

        let world = json!({"strFrame": "r2", "monsters": [
            {"objData": {"strMonName": "Shé🐉"}, "dataLeaf": {"MonMapID": 1, "strFrame": "r1"}},
            {"objData": {}, "dataLeaf": {"MonMapID": 1.5, "strFrame": "R2"}},
            {"objData": {"strMonName": "\u{a0}SHÉ🐉\t"}, "dataLeaf": {"MonMapID": 2, "strFrame": "R2", "intState": 0}},
            {"objData": {"strMonName": "Shé🐉"}, "dataLeaf": {"MonMapID": 3, "strFrame": "r2", "intState": 1}}
        ]});
        bridge.call("setWorld", vec![from_json(world)]).unwrap();
        for name in [" * ", " shé🐉 "] {
            let query = MonsterQuery::Name(name.into());
            let found = monster(&bridge, &query).unwrap().unwrap();
            assert_eq!(found.mon_map_id, MonMapId(2));
            assert_eq!(found.state, Some(State::Dead));
            assert_eq!(monster_here(&bridge, &query).unwrap(), Some(found));
        }
        let away = MonsterQuery::MonMapId {
            mon_map_id: MonMapId(1),
        };
        assert_eq!(monster_here(&bridge, &away).unwrap(), None);
        assert_eq!(
            monster(&bridge, &away).unwrap().unwrap().mon_map_id,
            MonMapId(1)
        );
    }
}
