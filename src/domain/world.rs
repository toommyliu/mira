mod area;

pub(crate) use area::WorldState;

use std::{cmp::Reverse, collections::BTreeMap, time::Duration};

use serde::{Deserialize, Deserializer, Serialize};

use super::{
    POLL, Readiness, State, arrive,
    auras::{self, Aura},
    events::{GameEvent, Kind, Myself},
    player, poll, wait_for_action, wait_until_ready,
};
use crate::bridge::{
    self, CallError, Event, Format, GameAction, Lagged, Loader, Packet, Subscription, Value,
    packets::{disconnected, wire},
};

const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const DROPS_TIMEOUT: Duration = Duration::from_secs(5);
const MOVE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum MonsterQuery {
    Name(String),
    MonMapId {
        #[serde(rename = "monMapId")]
        mon_map_id: f64,
    },
}

impl MonsterQuery {
    pub(super) fn matches(&self, monster: &Monster) -> bool {
        self.picks(monster.mon_map_id, &monster.name)
    }

    fn picks(&self, mon_map_id: f64, monster_name: &str) -> bool {
        match self {
            MonsterQuery::Name(name) => {
                let name = name.trim();
                name == "*" || monster_name.trim().to_lowercase() == name.to_lowercase()
            }
            MonsterQuery::MonMapId { mon_map_id: wanted } => mon_map_id == *wanted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Monster {
    pub(crate) mon_map_id: f64,
    pub(super) monster_id: f64,
    pub(super) name: String,
    pub(super) race: String,
    pub(crate) cell: String,
    pub(super) hp: f64,
    pub(super) max_hp: f64,
    pub(super) level: f64,
    pub(super) state: Option<State>,
    pub(super) auras: Vec<Aura>,
    #[serde(skip)]
    pub(super) available: bool,
    pub(crate) aggressive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Drop {
    pub(super) item_id: i32,
    pub(super) name: String,
    pub(super) quantity: i32,
    pub(super) rate: Option<f64>,
    pub(super) boosted_rate: Option<f64>,
    pub(super) event_drop: bool,
    pub(super) quest_gated: bool,
    pub(super) required_quest_ids: Vec<i64>,
    #[serde(skip)]
    pub(super) category: String,
    #[serde(skip)]
    pub(super) member: bool,
    #[serde(skip)]
    pub(super) coins: bool,
    #[serde(skip)]
    pub(super) rarity: Option<i32>,
    #[serde(skip)]
    pub(super) max_stack: Option<i32>,
    #[serde(skip)]
    pub(super) varies: bool,
    #[serde(skip)]
    pub(super) gating_quests: Vec<String>,
    #[serde(skip)]
    pub(super) objective_of: Vec<String>,
}

pub(crate) fn cell_state(loader: &impl Loader) -> String {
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

pub(crate) fn cells(loader: &impl Loader) -> Result<Vec<String>, CallError> {
    Ok(texts(bridge::world::get_cells(loader)?))
}

pub(crate) fn cell_pads(loader: &impl Loader) -> Result<Vec<String>, CallError> {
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
) -> Result<Option<JumpChoices>, CallError> {
    let choices = poll(POLL, MOVE_TIMEOUT, || {
        let mut fields = match bridge::world::get_jump_choices(loader, include_cells) {
            Ok(Value::Null) => return Ok(Some(None)),
            Ok(Value::Object(fields)) => fields,
            Ok(_) | Err(CallError::Threw { .. } | CallError::NotReady(_)) => return Ok(None),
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
        Event::SmartFoxDebug { .. } => sent_move(event).is_some(),
        event => Kind::MapJoined.wants(event) || Kind::CellChanged.wants(event),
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

pub(crate) enum Departure {
    Cell { cell: String, pad: String },
    Map,
}

pub(crate) fn departure(event: &Event) -> Option<Departure> {
    let Event::SmartFoxDebug { line } = event else {
        return None;
    };
    let (command, rest) = line
        .strip_prefix("[Sending - STR]: %xt%zm%")?
        .split_once('%')?;
    if !matches!(command, "moveToCell" | "cmd" | "house") {
        return None;
    }
    let mut fields = rest.trim_end().split('%');
    match (command, fields.next()?, fields.next()?, fields.next()?) {
        ("moveToCell", _room, cell, pad) => Some(Departure::Cell {
            cell: cell.to_owned(),
            pad: pad.to_owned(),
        }),
        ("cmd", _, "tfer" | "goto", _) | ("house", ..) => Some(Departure::Map),
        _ => None,
    }
}

fn sent_move(event: &Event) -> Option<Settle> {
    match departure(event)? {
        Departure::Cell { cell, pad } => Some(Settle::At { cell, pad }),
        Departure::Map => None,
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
    Kind::MapJoined.read(&event, &Myself(loader), &mut moved);
    Kind::CellChanged.read(&event, &Myself(loader), &mut moved);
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

async fn settled(loader: &impl Loader, settle: &Settle) -> Result<Option<Arrival>, CallError> {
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
            Err(CallError::Threw { .. } | CallError::NotReady(_)) => false,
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

pub(crate) fn area_id(loader: &impl Loader) -> Result<f64, CallError> {
    if let Some(id) = loader
        .state()
        .and_then(|state| state.world.assigned()?.area_id)
    {
        return Ok(f64::from(id));
    }
    Ok(bridge::flash::get_game_object(loader, "world.curRoom")?
        .and_then(|json| serde_json::from_str::<f64>(&json).ok())
        .unwrap_or(0.0))
}

pub(crate) fn room_number(loader: &impl Loader) -> Result<Option<u32>, CallError> {
    if let Some(room) = loader
        .state()
        .and_then(|state| state.world.assigned()?.room)
    {
        return Ok(Some(room));
    }
    let area = bridge::flash::get_game_object(loader, "world.strAreaName")?
        .and_then(|json| serde_json::from_str::<String>(&json).ok());
    Ok(area.as_deref().and_then(room_in))
}

pub(super) fn room_in(area: &str) -> Option<u32> {
    let (_, number) = area.rsplit_once('-')?;
    number.parse().ok()
}

pub(crate) fn monsters(
    loader: &impl Loader,
    cell: Option<&str>,
) -> Result<Vec<Monster>, CallError> {
    // Ruffle replaces unpaired UTF-16 surrogates when a cell name reaches Rust.
    let scope = cell.filter(|name| !name.contains(char::REPLACEMENT_CHARACTER));
    let Value::List(rows) = bridge::world::get_monsters(loader, scope)? else {
        return Ok(Vec::new());
    };
    Ok(rows
        .into_iter()
        .filter_map(monster_from)
        .filter(|monster| cell.is_none_or(|cell| monster.cell.eq_ignore_ascii_case(cell)))
        .collect())
}

pub(crate) fn monster(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<Monster>, CallError> {
    let matches = find_monsters(loader, None, query, true)?;
    if matches.len() <= 1 {
        return Ok(matches.into_iter().next());
    }
    let here = bridge::player::get_cell(loader)?.unwrap_or_default();
    Ok(matches
        .into_iter()
        .min_by_key(|monster| !monster.cell.eq_ignore_ascii_case(&here)))
}

pub(super) fn matching_monsters(
    loader: &impl Loader,
    cell: Option<&str>,
    query: &MonsterQuery,
) -> Result<Vec<Monster>, CallError> {
    find_monsters(loader, cell, query, false)
}

fn find_monsters(
    loader: &impl Loader,
    cell: Option<&str>,
    query: &MonsterQuery,
    first: bool,
) -> Result<Vec<Monster>, CallError> {
    let (id, name, index) = match query {
        MonsterQuery::Name(name) => (0.0, Some(name.trim().to_lowercase()), None),
        MonsterQuery::MonMapId { mon_map_id } => (
            *mon_map_id,
            None,
            loader
                .state()
                .and_then(|state| state.world.position(*mon_map_id, cell)),
        ),
    };
    let scope = cell.filter(|name| !name.contains(char::REPLACEMENT_CHARACTER));
    let Value::List(rows) =
        bridge::world::find_monsters(loader, scope, Some(id), name.as_deref(), Some(first), index)?
    else {
        return Ok(Vec::new());
    };
    Ok(rows
        .into_iter()
        .filter_map(monster_from)
        .filter(|monster| {
            cell.is_none_or(|cell| monster.cell.eq_ignore_ascii_case(cell))
                && query.matches(monster)
        })
        .collect())
}

pub(crate) fn monster_here(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<Monster>, CallError> {
    let cell = bridge::player::get_cell(loader)?.unwrap_or_default();
    Ok(find_monsters(loader, Some(&cell), query, true)?
        .into_iter()
        .next())
}

pub(crate) fn monster_available(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<bool, CallError> {
    Ok(available_mon_map_id(loader, query)?.is_some())
}

pub(crate) fn available_mon_map_id(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<f64>, CallError> {
    first_available_mon_map_id(loader, std::slice::from_ref(query), |_| true)
}

pub(crate) fn first_available_mon_map_id(
    loader: &impl Loader,
    queries: &[MonsterQuery],
    keep: impl Fn(f64) -> bool,
) -> Result<Option<f64>, CallError> {
    if queries.is_empty() {
        return Ok(None);
    }
    let Value::List(rows) = bridge::world::get_available_monsters_here(loader)? else {
        return Ok(None);
    };
    let here: Vec<(f64, String)> = rows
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
            (id > 0.0).then_some((id, name))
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
    subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription,
    query: &MonsterQuery,
) -> Result<Option<Vec<Drop>>, CallError> {
    if !wait_until_ready(loader).await? {
        return Ok(None);
    }
    let Some(monster) = monster_here(loader, query)? else {
        return Ok(None);
    };
    let id = monster.mon_map_id;
    let replies = subscribe(|_| true).first_matching(move |event| {
        let Event::ExtensionResponse { packet } = event else {
            return matches!(event, Event::Connection { .. } | Event::Loaded);
        };
        if packet.is::<player::MoveToAreaPacket>() {
            return true;
        }
        if packet.is::<ReplaceMonsterLine>() {
            return packet
                .read::<ReplaceMonsterLine>()
                .and_then(|line| line.id)
                .is_none_or(|slot| slot == id);
        }
        !packet.is_local()
            && packet
                .read::<MonsterDropsPacket>()
                .is_some_and(|reply| reply.mon_map_id == Some(id))
    });
    if !bridge::world::request_monster_drops(loader, id)? {
        return Ok(None);
    }
    let event = tokio::select! {
        biased;
        () = replies.expired() => return Ok(None),
        event = tokio::time::timeout(DROPS_TIMEOUT, replies.next()) => event,
    };
    let Ok(Ok(Event::ExtensionResponse { packet })) = event else {
        return Ok(None);
    };
    Ok(packet.read::<MonsterDropsPacket>().map(|packet| {
        packet
            .items
            .iter()
            .filter_map(|(id, item)| item.as_drop(id))
            .collect()
    }))
}

pub(crate) async fn set_spawn_point(
    loader: &impl Loader,
    cell: Option<&str>,
    pad: Option<&str>,
) -> Result<bool, CallError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    bridge::world::set_spawn_point(loader, cell, pad)?;
    Ok(true)
}

pub(crate) async fn get_map_item(loader: &impl Loader, item_id: i32) -> Result<bool, CallError> {
    if !wait_until_ready(loader).await? || !wait_for_action(loader, GameAction::GetMapItem).await? {
        return Ok(false);
    }
    bridge::world::get_map_item(loader, item_id)?;
    Ok(true)
}

pub(crate) async fn load_swf(loader: &impl Loader, swf: &str) -> Result<bool, CallError> {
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

pub(crate) async fn reload(loader: &impl Loader) -> Result<bool, CallError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    bridge::world::reload(loader)?;
    map_loaded(loader).await
}

async fn map_loaded(loader: &impl Loader) -> Result<bool, CallError> {
    arrive(loader, LOAD_TIMEOUT, |readiness| {
        if readiness != Readiness::Ready {
            return Ok(None);
        }
        let cell = bridge::player::get_cell(loader)?.unwrap_or_default();
        Ok(bridge::world::is_cell_ready(loader, &cell, None)?.then_some(true))
    })
    .await
}

fn texts(value: Value) -> Vec<String> {
    let Value::List(items) = value else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|item| match item {
            Value::String(text) => Some(text),
            _ => None,
        })
        .collect()
}

pub(crate) fn monster_from(value: Value) -> Option<Monster> {
    let Value::Object(mut fields) = value else {
        return None;
    };
    let auras = fields
        .remove("auras")
        .map_or_else(Vec::new, auras::from_rows);
    let number = |key: &str| match fields.get(key) {
        Some(Value::Number(number)) if number.is_finite() => *number,
        _ => 0.0,
    };
    let text = |key: &str| match fields.get(key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    let mon_map_id = number("monMapId");
    (mon_map_id > 0.0).then(|| Monster {
        mon_map_id,
        monster_id: number("monsterId"),
        name: text("name"),
        race: text("race"),
        cell: text("cell"),
        hp: number("hp"),
        max_hp: number("maxHp"),
        level: number("level"),
        state: match fields.get("state") {
            Some(Value::Number(state)) => wire::whole(*state).and_then(State::from_game),
            _ => None,
        },
        auras,
        available: matches!(fields.get("available"), Some(Value::Bool(true))),
        aggressive: matches!(fields.get("aggressive"), Some(Value::Bool(true))),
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
    _cmd: String,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "id_list")]
    pub(crate) ids: Vec<i32>,
}

impl Packet for RespawnMonLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "respawnMon";
}

#[derive(Deserialize)]
pub(crate) struct ReplaceMonsterLine {
    _cmd: String,
    _room: serde::de::IgnoredAny,
    #[serde(default, deserialize_with = "wire::number")]
    pub(crate) id: Option<f64>,
    #[serde(default)]
    _monster: Option<serde::de::IgnoredAny>,
}

impl Packet for ReplaceMonsterLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "spcs";
}

#[derive(Deserialize)]
pub(crate) struct MonsterStateLine {
    _cmd: String,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "wire::number")]
    pub(crate) id: Option<f64>,
    _state: serde::de::IgnoredAny,
}

impl Packet for MonsterStateLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "mtls";
}

#[derive(Deserialize)]
pub(crate) struct MonsterStatePacket {
    #[serde(default, deserialize_with = "wire::number")]
    pub(crate) id: Option<f64>,
}

impl Packet for MonsterStatePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "mtls";
}

fn id_list<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<i32>, D::Error> {
    let ids = match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(ids) => ids,
        serde_json::Value::Number(id) => id.to_string(),
        _ => String::new(),
    };
    Ok(ids
        .split(',')
        .filter_map(|id| id.trim().parse().ok())
        .collect())
}

#[derive(Deserialize)]
pub(crate) struct MonsterDropsPacket {
    #[serde(rename = "MonMapID", default, deserialize_with = "wire::number")]
    mon_map_id: Option<f64>,
    #[serde(default, deserialize_with = "wire::keyed")]
    items: Vec<(String, DropItem)>,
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
    fn as_drop(&self, key: &str) -> Option<Drop> {
        let item_id = self
            .item_id
            .or_else(|| key.parse().ok())
            .filter(|id| *id > 0)?;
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
                "world.findMonsters" => {
                    let [
                        _cell,
                        Value::Number(id),
                        name,
                        Value::Bool(true),
                        Value::Number(-1.0),
                    ] = args
                    else {
                        panic!("unexpected monster lookup {args:?}");
                    };
                    let found = LAIR
                        .into_iter()
                        .filter(|(slot, label, ..)| match name {
                            Value::Null => slot == id,
                            Value::String(name) => name == "*" || name.eq_ignore_ascii_case(label),
                            _ => panic!("unexpected selector {name:?}"),
                        })
                        .min_by_key(|(_, _, cell, ..)| *cell != scene.cell);
                    Value::List(
                        found
                            .into_iter()
                            .map(|(id, name, cell, state, available)| {
                                monster_row(id, name, cell, state, available)
                            })
                            .collect(),
                    )
                }
                "world.getMonsters" => Value::List(
                    LAIR.into_iter()
                        .filter(|(_, _, cell, ..)| match args {
                            [Value::Null] => true,
                            [Value::String(wanted)] => cell.eq_ignore_ascii_case(wanted),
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
                "flash.getGameObject" => match &args[0] {
                    Value::String(path) if path == "world.strAreaName" => scene
                        .area
                        .map_or(Value::Null, |area| Value::String(json!(area).to_string())),
                    Value::String(path) if path == "world.curRoom" => scene
                        .room
                        .map_or(Value::Null, |room| Value::String(room.to_string())),
                    other => panic!("unexpected path {other:?}"),
                },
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
                "12": { "sName": "Frog Hat", "iQty": 1, "iRate": 2.5,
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
            assert_eq!(args, [scopes.next().unwrap()]);
            game.call(callback, args.to_vec())
        });
        let all = monsters(&loader, None).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(loader.calls(), ["world.getMonsters"]);
        assert_eq!(monsters(&loader, Some("R2")).unwrap(), all[..2]);
        assert_eq!(loader.calls(), ["world.getMonsters", "world.getMonsters"]);
        assert_eq!(
            serde_json::to_value(&all[0]).unwrap(),
            json!({ "monMapId": 1.0, "monsterId": 101.0, "name": "Frogzard", "race": "Beast",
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
    fn queries_prefer_the_current_cell_and_search_the_whole_map() {
        let (loader, _) = scene(quiet("r2"), Rc::default(), Vec::new());
        let id = |query: MonsterQuery| {
            monster(&loader, &query)
                .unwrap()
                .map(|monster| monster.mon_map_id)
        };
        assert_eq!(id(MonsterQuery::Name("  FROGZARD ".into())), Some(1.0));
        assert_eq!(id(MonsterQuery::Name("*".into())), Some(1.0));
        assert_eq!(id(MonsterQuery::MonMapId { mon_map_id: 2.0 }), Some(2.0));
        assert_eq!(id(MonsterQuery::MonMapId { mon_map_id: 3.0 }), Some(3.0));
        assert_eq!(id(MonsterQuery::Name("Slime".into())), Some(3.0));
        assert_eq!(id(MonsterQuery::Name("Goblin".into())), None);
        assert_eq!(loader.calls(), ["world.findMonsters"; 6]);
        let slime = MonsterQuery::Name("Slime".into());
        assert_eq!(crate::domain::taunt::sight(&loader, &slime).unwrap(), None);
        let (elsewhere, _) = scene(quiet("r3"), Rc::default(), Vec::new());
        let nearest = monster(&elsewhere, &MonsterQuery::Name("*".into())).unwrap();
        assert_eq!(nearest.map(|monster| monster.mon_map_id), Some(3.0));
        let available = |query: MonsterQuery| monster_available(&loader, &query).unwrap();
        let calls = loader.total_calls();
        assert!(available(MonsterQuery::Name("frogzard".into())));
        assert_eq!(loader.total_calls() - calls, 1);
        assert!(!available(MonsterQuery::MonMapId { mon_map_id: 2.0 }));
        assert!(!available(MonsterQuery::Name("Slime".into())));
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn live_lookup_preserves_order_duplicates_and_sparse_fields() {
        let (_player, loader) =
            bridge::tests::as3_fixture("as3/tests/reads", "target/find-monsters.swf");
        let layout = json!([
            {"MonMapID":"5","strFrame":"r1"},
            {"MonMapID":5,"strFrame":"r2"},
            {"MonMapID":7,"strFrame":"r2"},
            {"MonMapID":8,"strFrame":"r1"}
        ]);
        let scene = json!({"strFrame":"R2","monmap":layout,"monsters":[
            {"objData":{"MonID":41,"strMonName":"Bat"},"dataLeaf":{"MonMapID":5,"strFrame":"r1","intState":"1"}},
            {"objData":{"MonID":"42","strMonName":" BAT ","bRed":"1"},"dataLeaf":{"MonMapID":"5","strFrame":"r2","intState":"0"}},
            {"objData":{"MonID":43,"strMonName":"Rat"},"dataLeaf":{"MonMapID":7,"strFrame":"r2"}},
            {"objData":{"MonID":44,"strMonName":"Rat"},"dataLeaf":{"MonMapID":8,"strFrame":"r1","intState":"2"}}
        ]});
        loader.call("setWorld", vec![value(scene.clone())]).unwrap();
        let joined = Event::ExtensionResponse {
            packet: json!({"type":"json","dataObj":{"cmd":"moveToArea","areaName":"lair-3","monmap":layout}}).to_string().into(),
        };
        loader.state().unwrap().observe(&joined);
        let slot = |mon_map_id| MonsterQuery::MonMapId { mon_map_id };
        let name = |text: &str| MonsterQuery::Name(text.to_owned());
        let one = |query| monster(&loader, &query).unwrap().unwrap();
        let all = monsters(&loader, None).unwrap();
        assert_eq!(one(slot(5.0)), all[1]);
        assert_eq!(one(name("  bat ")), all[1]);
        assert_eq!(one(name("*")), all[1]);
        assert!(all[1].aggressive);
        assert_eq!(all[1].state, Some(State::Dead));
        assert_eq!(one(slot(7.0)).state, None);
        assert_eq!(one(slot(8.0)), all[3]);
        assert_eq!(
            matching_monsters(&loader, None, &slot(5.0)).unwrap(),
            all[..2]
        );
        assert_eq!(
            matching_monsters(&loader, Some("R1"), &name("rat")).unwrap(),
            all[3..]
        );
        assert_eq!(
            bridge::world::find_monsters(&loader, None, Some(5.0), None, Some(true), None)
                .map(|rows| match rows {
                    Value::List(rows) => rows.len(),
                    _ => panic!("missing row"),
                })
                .unwrap(),
            1
        );
        let mut changed = scene;
        changed["monsters"][2]["dataLeaf"]["MonMapID"] = json!(9);
        changed["monsters"][3]["dataLeaf"]["MonMapID"] = json!(7);
        changed["monsters"][0]["objData"]["strMonName"] = json!("Éclair");
        loader.call("setWorld", vec![value(changed)]).unwrap();
        assert_eq!(one(slot(7.0)).monster_id, 44.0);
        assert_eq!(one(slot(9.0)).monster_id, 43.0);
        assert_eq!(one(name("éclair")).monster_id, 41.0);
        assert_eq!(one(name("bat")).monster_id, 42.0);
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
        let (loader, _) = scene(quiet("Enter"), Rc::default(), Vec::new());
        assert_eq!(area_id(&loader).unwrap(), 0.0);
    }

    #[test]
    fn a_departure_is_a_cell_move_or_a_map_transfer_the_client_sends() {
        let line = |line: &str| Event::SmartFoxDebug { line: line.into() };
        let leaves = |packet: &str| match departure(&line(&format!("[Sending - STR]: {packet}\n")))
        {
            Some(Departure::Cell { cell, pad }) => format!("{cell} {pad}"),
            Some(Departure::Map) => "map".into(),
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
        assert!(departure(&received).is_none());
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
            Err(CallError::NotReady("world.getLocation")),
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
    async fn replaced_monster_slots_cannot_supply_an_earlier_drop_request() {
        LocalSet::new()
            .run_until(async {
                for interruption in [
                    json!({"type":"json","dataObj":{"cmd":"moveToArea","areaId":33}}),
                    json!({"type":"str","dataObj":["spcs","-1","1","99"]}),
                ] {
                    let events = Rc::new(Events::default());
                    let (loader, _) = scene(
                        quiet("r2"),
                        events.clone(),
                        vec![interruption, drops_reply(1.0)],
                    );
                    let result = monster_drops(
                        &loader,
                        |wants| events.subscribe(wants),
                        &MonsterQuery::Name("Frogzard".into()),
                    )
                    .await;
                    assert_eq!(result, Ok(None));
                }
            })
            .await;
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
                events.publish(&Event::ExtensionResponse {
                    packet:
                        json!({ "type": "json", "dataObj": { "cmd": "monsterDrops", "MonMapID": 1, "items": {} } })
                            .to_string().into(),
                });
                let drops = monster_drops(&loader, |wants| events.subscribe(wants), &MonsterQuery::Name("Frogzard".into()))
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
                    |wants| events.subscribe(wants),
                    &slime,
                )
                .await;
                assert_eq!(missing.unwrap(), None);
                let unanswered = monster_drops(
                    &loader,
                    |wants| events.subscribe(wants),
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
            "flash.getGameObject" | "flash.isNull" => Err(CallError::Threw {
                callback,
                message: "the map is null".into(),
            }),
            other => panic!("unexpected call {other}"),
        });
        assert_eq!(load_swf(&loader, "missing.swf").await, Ok(false));
        assert!(loader.count("flash.getGameObject") > 0);
    }
}
