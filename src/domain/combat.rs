use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{
    pin, select,
    time::{Instant, sleep, timeout, timeout_at},
};

use super::{
    POLL, State,
    auras::{self, AuraChange},
    auth,
    counter_attack::CounterAttacks,
    drops::{self, DropItemPacket, GetDropPacket},
    has_avatar,
    inventory::{self, AddItemsPacket, ItemQuery, TurnInPacket},
    items::{self, Ensured},
    player,
    players::{self, FightPlayer, RoomPlayer},
    poll,
    rotation::Fighter,
    state::Session,
    taunt::{Acknowledged, Applied},
    world::{self, Monster, MonsterQuery, MonsterStateLine, MonsterStatePacket, RespawnMonLine},
};
use crate::bridge::{
    self, CallError, Event, Format, Interruption, Lagged, Loader, Packet, Packets, Subscription,
    Value, packets::wire,
};

pub(crate) const TICK: Duration = Duration::from_millis(200);
pub(crate) const MIN_SKILL_INTERVAL: Duration = Duration::from_millis(50);
const CONSUMED_TIMEOUT: Duration = Duration::from_secs(5);
const EXIT_TIMEOUT: Duration = Duration::from_millis(2_500);
const EXIT_DEADLINE: Duration = Duration::from_secs(10);
const STAY_IDLE: Duration = Duration::from_millis(500);
pub(crate) const DEFAULT_ROTATION: [Skill; 4] = [Skill(1), Skill(2), Skill(3), Skill(4)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub(crate) struct Skill(u8);

impl Skill {
    pub(crate) fn index(self) -> i32 {
        i32::from(self.0)
    }

    fn consumable(self) -> bool {
        self.0 == 5
    }
}

impl From<Skill> for u8 {
    fn from(skill: Skill) -> Self {
        skill.0
    }
}

impl TryFrom<u8> for Skill {
    type Error = String;

    fn try_from(slot: u8) -> Result<Self, Self::Error> {
        if slot <= 5 {
            Ok(Skill(slot))
        } else {
            Err(format!("skill {slot} is not a slot from 0 to 5"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Target {
    Monster(Monster),
    Player(RoomPlayer),
}

pub(crate) fn target(loader: &impl Loader) -> Result<Option<Target>, CallError> {
    let target = bridge::combat::get_target(loader)?;
    let Value::Object(fields) = &target else {
        return Ok(None);
    };
    Ok(match fields.get("type") {
        Some(Value::String(kind)) if kind == "monster" => {
            world::monster_from(target).map(Target::Monster)
        }
        Some(Value::String(kind)) if kind == "player" => {
            players::player_from(target).map(Target::Player)
        }
        _ => None,
    })
}

pub(crate) async fn attack(
    loader: &impl Loader,
    counter_attacks: &CounterAttacks,
    query: &MonsterQuery,
) -> Result<bool, CallError> {
    loader.moves().calm().await;
    match world::available_mon_map_id(loader, query)? {
        Some(id) if !counter_attacks.countering(id) => attack_id(loader, id),
        _ => Ok(false),
    }
}

pub(crate) fn targets_countering(
    loader: &impl Loader,
    counter_attacks: &CounterAttacks,
) -> Result<bool, CallError> {
    Ok(counter_attacks.any()
        && matches!(target(loader)?, Some(Target::Monster(monster)) if counter_attacks.countering(monster.mon_map_id)))
}

pub(crate) fn fight_any(
    loader: &impl Loader,
    counter_attacks: &CounterAttacks,
    fighter: &mut Fighter,
) -> Result<(), CallError> {
    if loader.moves().moving() || !auth::in_game(loader)? {
        return Ok(());
    }
    let player_auras = counter_attacks
        .enabled()
        .then(|| auras::player(loader))
        .transpose()?;
    if player_auras
        .as_deref()
        .is_some_and(|auras| counter_attacks.held_by(auras))
        || targets_countering(loader, counter_attacks)?
    {
        return Ok(());
    }
    let attacked = if bridge::combat::has_target(loader)? {
        true
    } else {
        fighter.restart();
        attack_any(loader, counter_attacks)?
    };
    if attacked {
        fighter.act(loader, player_auras)?;
    }
    Ok(())
}

pub(super) fn targeting(loader: &impl Loader, id: f64) -> Result<bool, CallError> {
    Ok(matches!(target(loader)?, Some(Target::Monster(monster)) if monster.mon_map_id == id))
}

fn attack_any(loader: &impl Loader, counter_attacks: &CounterAttacks) -> Result<bool, CallError> {
    let Value::List(ids) = bridge::world::get_available_monster_map_ids(loader)? else {
        return Ok(false);
    };
    match ids.into_iter().find_map(|id| match id {
        Value::Number(id) if !counter_attacks.countering(id) => Some(id),
        _ => None,
    }) {
        Some(id) => attack_id(loader, id),
        None => Ok(false),
    }
}

pub(super) fn attack_id(loader: &impl Loader, id: f64) -> Result<bool, CallError> {
    bridge::combat::attack_monster(loader, selector("monsterMapId", Value::Number(id)))
}

pub(crate) async fn hunt(
    loader: &impl Loader,
    subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription,
    query: &MonsterQuery,
    most_matches: bool,
) -> Result<Option<Monster>, CallError> {
    let Sought::Found { here, prey } = wait_for_target(
        loader,
        subscribe(target_changes),
        query,
        TargetSearch::Map { most_matches },
    )
    .await?
    else {
        return Ok(None);
    };
    if prey.cell.eq_ignore_ascii_case(&here) {
        return Ok(Some(prey));
    }
    let begun = loader.moves().begun();
    let reached = player::jump(loader, &prey.cell, None, true).await?;
    let only_this_jump = loader.moves().begun() == begun + 1;
    Ok((reached && only_this_jump).then_some(prey))
}

enum Sought {
    Found { here: String, prey: Monster },
    Absent,
    Moved,
    OutOfGame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetSearch {
    Cell,
    Map { most_matches: bool },
}

fn target_changes(event: &Event) -> bool {
    Packets::<RespawnMonLine>::wants(event)
        || Packets::<MonsterStateLine>::wants(event)
        || Packets::<MonsterStatePacket>::wants(event)
        || Packets::<CtPacket>::wants(event)
        || world::moves(event)
}

async fn wait_for_target(
    loader: &impl Loader,
    changes: Subscription,
    query: &MonsterQuery,
    search: TargetSearch,
) -> Result<Sought, CallError> {
    let mut calm = loader.moves().calm().await;
    changes.clear();
    if !auth::in_game(loader)? {
        return Ok(Sought::OutOfGame);
    }
    let Some(here) = bridge::player::get_cell(loader)? else {
        return Ok(Sought::OutOfGame);
    };
    let cell = match search {
        TargetSearch::Cell => Some(here.as_str()),
        TargetSearch::Map { .. } => None,
    };
    loop {
        let mut matches = world::matching_monsters(loader, cell, query)?;
        matches.retain(|monster| !monster.cell.is_empty());
        if matches.is_empty() {
            return Ok(Sought::Absent);
        }
        let mut alive = matches.iter().filter(|monster| {
            if monster.cell.eq_ignore_ascii_case(&here) {
                monster.available
            } else {
                matches!(monster.state, Some(State::Idle | State::Combat))
            }
        });
        let prey = match search {
            TargetSearch::Cell => alive.next(),
            TargetSearch::Map { most_matches } => world::hunt_target(alive, &here, most_matches),
        };
        if let Some(prey) = prey {
            return Ok(Sought::Found {
                here,
                prey: prey.clone(),
            });
        }
        let rescan = matches
            .iter()
            .any(|monster| {
                monster.cell.eq_ignore_ascii_case(&here)
                    && !monster.available
                    && matches!(monster.state, Some(State::Idle | State::Combat))
            })
            .then(|| Instant::now() + TICK);
        loop {
            let drained = async {
                match rescan {
                    Some(deadline) => timeout_at(deadline, changes.drain()).await.ok(),
                    None => Some(changes.drain().await),
                }
            };
            let batch = select! {
                biased;
                () = calm.breaks() => return Ok(Sought::Moved),
                batch = drained => batch,
            };
            let Some(batch) = batch else {
                break;
            };
            let mut recheck = batch.lagged;
            for event in batch.events {
                if world::moves(&event) {
                    if world::left_cell(loader, event, &here) {
                        return Ok(Sought::Moved);
                    }
                } else if !recheck {
                    recheck = monster_returned(&event, &matches);
                }
            }
            if recheck {
                break;
            }
        }
        if !auth::in_game(loader)? {
            return Ok(Sought::OutOfGame);
        }
        if !bridge::player::get_cell(loader)?.is_some_and(|cell| cell.eq_ignore_ascii_case(&here)) {
            return Ok(Sought::Moved);
        }
    }
}

fn monster_returned(event: &Event, matches: &[Monster]) -> bool {
    let matching = |id: f64| matches.iter().any(|monster| monster.mon_map_id == id);
    let Event::ExtensionResponse { packet } = event else {
        return false;
    };
    if let Some(respawn) = packet.read::<RespawnMonLine>() {
        return respawn.ids.iter().copied().map(f64::from).any(matching);
    }
    if let Some(line) = packet.read::<MonsterStateLine>() {
        return line.id.is_some_and(matching);
    }
    if let Some(update) = packet.read::<MonsterStatePacket>() {
        return update.id.is_some_and(matching);
    }
    packet.read::<CtPacket>().is_some_and(|packet| {
        packet.monsters.iter().any(|(id, monster)| {
            monster.as_ref().is_some_and(MonsterState::alive) && id.parse().is_ok_and(matching)
        })
    })
}

pub(crate) async fn exit(loader: &impl Loader) -> Result<bool, CallError> {
    match player::state(loader)? {
        Some(State::Idle) => return Ok(true),
        Some(State::Combat) => {}
        Some(State::Dead) | None => return Ok(false),
    }
    let _moving = loader.moves().begin();
    let here = bridge::player::get_cell(loader)?.unwrap_or_default();
    let pad = bridge::player::get_pad(loader)?;
    let cells = exit_cells(
        world::cells(loader)?,
        &world::monsters(loader, None)?,
        &here,
    );
    let leave = async {
        for cell in cells.iter().cycle() {
            bridge::combat::cancel_auto_attack(loader)?;
            bridge::combat::cancel_target(loader)?;
            let pad = pad.as_deref().filter(|_| cell.eq_ignore_ascii_case(&here));
            player::jump(loader, cell, pad, false).await?;
            if let Some(left) = settle(loader).await? {
                return Ok(left);
            }
        }
        Ok(false)
    };
    timeout(EXIT_DEADLINE, leave).await.unwrap_or(Ok(false))
}

fn exit_cells(cells: Vec<String>, monsters: &[Monster], here: &str) -> Vec<String> {
    let occupied = |cell: &str, aggressive: bool| {
        monsters.iter().any(|monster| {
            monster.cell.eq_ignore_ascii_case(cell) && (monster.aggressive || !aggressive)
        })
    };
    let mut cells: Vec<String> = cells
        .into_iter()
        .filter(|cell| {
            !matches!(cell.to_ascii_lowercase().as_str(), "" | "blank" | "wait")
                && !occupied(cell, true)
        })
        .collect();
    cells.sort_by_key(|cell| (occupied(cell, false), !cell.eq_ignore_ascii_case(here)));
    cells
}

async fn settle(loader: &impl Loader) -> Result<Option<bool>, CallError> {
    let mut idle_since = None;
    poll(POLL, EXIT_TIMEOUT, || {
        if !has_avatar(loader)? || !player::alive(loader)? {
            return Ok(Some(false));
        }
        if player::state(loader)? != Some(State::Idle) {
            idle_since = None;
            return Ok(None);
        }
        let since = *idle_since.get_or_insert_with(Instant::now);
        Ok((since.elapsed() >= STAY_IDLE).then_some(true))
    })
    .await
}

pub(crate) async fn use_skill(
    loader: &impl Loader,
    turn_ins: Packets<TurnInPacket>,
    counter_attacks: &CounterAttacks,
    skill: Skill,
    target: Option<&MonsterQuery>,
    force: bool,
    wait_until_ready: bool,
) -> Result<bool, CallError> {
    if wait_until_ready && !ready(loader, skill).await? {
        return Ok(false);
    }
    loader.moves().calm().await;
    if !has_avatar(loader)? || counter_attacks.holds_skills(loader)? {
        return Ok(false);
    }
    let selector = match target {
        None if targets_countering(loader, counter_attacks)? => return Ok(false),
        None => None,
        Some(query) => match world::available_mon_map_id(loader, query)? {
            Some(id) if !counter_attacks.countering(id) => {
                Some(selector("monsterMapId", Value::Number(id)))
            }
            _ => return Ok(false),
        },
    };
    let consumed = if skill.consumable() {
        match slotted_item(loader)? {
            None => return Ok(false),
            item_id => item_id,
        }
    } else {
        None
    };
    turn_ins.clear();
    if !bridge::combat::use_skill(loader, &skill.index().to_string(), selector, Some(force))? {
        return Ok(false);
    }
    let Some(item_id) = consumed else {
        return Ok(true);
    };
    Ok(turn_ins
        .answer(CONSUMED_TIMEOUT, |packet| {
            packet.took(item_id).then_some(())
        })
        .await
        .is_some())
}

fn slotted_item(loader: &impl Loader) -> Result<Option<i32>, CallError> {
    Ok(
        inventory::row(bridge::combat::get_consumable_skill_item(loader)?)
            .and_then(|row| row.positive("itemId")),
    )
}

async fn ready(loader: &impl Loader, skill: Skill) -> Result<bool, CallError> {
    loop {
        if !has_avatar(loader)? {
            return Ok(false);
        }
        let left = bridge::combat::get_skill_cooldown_remaining(loader, skill.index())?;
        if left <= 0 {
            return Ok(true);
        }
        sleep(Duration::from_millis(u64::from(left.unsigned_abs()))).await;
    }
}

#[derive(Deserialize)]
pub(crate) struct CtPacket {
    #[serde(rename = "m", default, deserialize_with = "section")]
    monsters: HashMap<String, Option<MonsterState>>,
    #[serde(default, deserialize_with = "section")]
    pub(super) anims: Vec<Option<Animation>>,
    #[serde(rename = "a", default, deserialize_with = "section")]
    pub(super) changes: Vec<Option<AuraChange>>,
    #[serde(rename = "p", default, deserialize_with = "section")]
    pub(super) players: HashMap<String, Option<FightPlayer>>,
    #[serde(default, deserialize_with = "section")]
    pub(super) sara: Vec<Option<Acknowledged>>,
    #[serde(default, deserialize_with = "section")]
    pub(super) sarsa: Vec<Option<Applied>>,
}

#[derive(Deserialize)]
struct MonsterState {
    #[serde(rename = "intState", default, deserialize_with = "wire::number")]
    state: Option<f64>,
    #[serde(rename = "intHP", default, deserialize_with = "wire::number")]
    hp: Option<f64>,
}

impl MonsterState {
    // Both fields are sparse. A contradiction invalidates a fight without confirming a kill.
    fn alive(&self) -> bool {
        self.state.is_some_and(|state| state > 0.0) || self.hp.is_some_and(|hp| hp > 0.0)
    }

    fn signals_death(&self) -> bool {
        self.state == Some(0.0) || self.hp.is_some_and(|hp| hp <= 0.0)
    }

    fn died(&self) -> bool {
        self.signals_death() && !self.alive()
    }
}

impl Packet for CtPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "ct";
    const ALIASES: &'static [&'static str] = &["cb"];
}

fn section<'de, D: serde::Deserializer<'de>, T: Deserialize<'de> + Default>(
    input: D,
) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Section<T> {
        Valid(T),
        Invalid(serde::de::IgnoredAny),
    }

    Ok(match Section::deserialize(input)? {
        Section::Valid(section) => section,
        Section::Invalid(_) => T::default(),
    })
}

#[derive(Deserialize)]
pub(crate) struct Animation {
    #[serde(default, deserialize_with = "message")]
    pub(crate) msg: String,
    #[serde(rename = "cInf", default, deserialize_with = "wire::text")]
    pub(crate) caster: String,
    #[serde(rename = "tInf", default, deserialize_with = "wire::text")]
    pub(crate) target: String,
}

fn message<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(text) => text,
        serde_json::Value::Array(lines) => lines
            .iter()
            .map(|line| line.as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    })
}

#[derive(Deserialize)]
pub(crate) struct UserMessagePacket {
    #[serde(rename = "s", default, deserialize_with = "wire::text")]
    pub(crate) text: String,
}

impl Packet for UserMessagePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "umsg";
}

impl CtPacket {
    pub(crate) fn deaths(&self) -> Vec<i32> {
        let mut deaths: Vec<i32> = self
            .monsters
            .iter()
            .filter(|(_, monster)| monster.as_ref().is_some_and(MonsterState::died))
            .filter_map(|(id, _)| id.parse().ok())
            .collect();
        deaths.sort_unstable();
        deaths
    }

    fn killed(&self, id: f64) -> bool {
        self.deaths()
            .into_iter()
            .any(|death| f64::from(death) == id)
    }
}

pub(crate) async fn kill(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    counter_attacks: &CounterAttacks,
    query: &MonsterQuery,
    mut fighter: Fighter,
    interval: Duration,
    priority: &[MonsterQuery],
) -> Result<bool, CallError> {
    let Sought::Found { prey, .. } =
        wait_for_target(loader, subscribe(target_changes), query, TargetSearch::Cell).await?
    else {
        return Ok(false);
    };
    let session = loader.state().map(|state| state.session());
    let engaged = Engaged(loader, session.as_deref());
    let killed = fight(
        loader,
        &subscribe,
        counter_attacks,
        prey.mon_map_id,
        &mut fighter,
        interval,
        priority,
    )
    .await;
    std::mem::forget(engaged);
    killed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Farmed {
    Held,
    Gone,
    NoRoom,
    Capped,
    Interrupted,
}

pub(crate) struct Goal<'a> {
    pub(crate) monster: &'a MonsterQuery,
    pub(crate) item: &'a ItemQuery,
    pub(crate) quantity: i32,
    pub(crate) search: TargetSearch,
}

pub(crate) async fn farm(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    counter_attacks: &CounterAttacks,
    goal: Goal<'_>,
    mut fighter: Fighter,
    interval: Duration,
    priority: &[MonsterQuery],
) -> Result<Farmed, CallError> {
    let session = loader.state().map(|state| state.session());
    let run = async {
        loader.moves().calm().await;
        let Some(start) = bridge::player::get_cell(loader)? else {
            return Ok(Farmed::Interrupted);
        };
        let (ensured, initial) =
            items::ensure_for_farm(loader, &subscribe, goal.item, goal.quantity).await?;
        match ensured {
            Ensured::Held => return Ok(Farmed::Held),
            Ensured::Stuck => return Ok(Farmed::NoRoom),
            Ensured::Missing => {}
        }
        let news = subscribe(item_news);
        let mut tally = Tally {
            loader,
            item: goal.item,
            wanted: goal.quantity,
            held: 0,
        };
        let progress = match initial {
            Some(held) => tally.count(held),
            None => tally.recount()?,
        };
        if let Some(done) = progress {
            return Ok(done);
        }
        if drops::item(loader, goal.item)?.is_some()
            && let Some(done) = tally.take(&subscribe).await?
        {
            return Ok(done);
        }
        let farming = Farming {
            loader,
            subscribe: &subscribe,
            counter_attacks,
            goal: &goal,
            start: &start,
            interval,
            priority,
        };
        let _engaged = Engaged(loader, session.as_deref());
        loop {
            let round = farming.round(&mut fighter);
            pin!(round);
            let finished = loop {
                select! {
                    biased;
                    event = news.next() => if let Some(done) = tally.hear(event, &subscribe).await? {
                        return Ok(done);
                    },
                    finished = &mut round => break finished?,
                }
            };
            if let Some(done) = finished {
                return Ok(done);
            }
        }
    };
    select! {
        biased;
        () = Session::expired(session.as_deref()) => Ok(Farmed::Interrupted),
        outcome = run => outcome,
    }
}

fn item_news(event: &Event) -> bool {
    Packets::<DropItemPacket>::wants(event)
        || Packets::<AddItemsPacket>::wants(event)
        || Packets::<GetDropPacket>::wants(event)
}

struct Tally<'a, L> {
    loader: &'a L,
    item: &'a ItemQuery,
    wanted: i32,
    held: i32,
}

impl<L: Loader> Tally<'_, L> {
    fn ours(&self, item_id: Option<i32>, name: &str) -> bool {
        match self.item {
            ItemQuery::ItemId { .. } => item_id.is_none() || self.item.picks(item_id, name),
            ItemQuery::Name(_) => name.is_empty() || self.item.picks(item_id, name),
        }
    }

    fn recount(&mut self) -> Result<Option<Farmed>, CallError> {
        let Some(held) = items::held(self.loader, self.item)? else {
            return Ok(Some(Farmed::Interrupted));
        };
        Ok(self.count(held))
    }

    fn count(&mut self, held: items::Held) -> Option<Farmed> {
        self.held = held.quantity;
        if held.quantity >= self.wanted {
            Some(Farmed::Held)
        } else if held.max_stack.is_some_and(|max| max < self.wanted) {
            Some(Farmed::Capped)
        } else {
            None
        }
    }

    async fn take(
        &mut self,
        subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    ) -> Result<Option<Farmed>, CallError> {
        if drops::accept(self.loader, subscribe, self.item).await? {
            return Ok(None);
        }
        let before = self.held;
        if let Some(done) = self.recount()? {
            return Ok(Some(done));
        }
        let refused = self.held <= before && drops::item(self.loader, self.item)?.is_some();
        Ok(refused.then_some(Farmed::NoRoom))
    }

    async fn hear(
        &mut self,
        event: Result<Event, Lagged>,
        subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    ) -> Result<Option<Farmed>, CallError> {
        let Ok(Event::ExtensionResponse { packet }) = event else {
            if event.is_ok() {
                return Ok(Some(Farmed::Interrupted));
            }
            if let Some(done) = self.recount()? {
                return Ok(Some(done));
            }
            if drops::item(self.loader, self.item)?.is_some() {
                return self.take(subscribe).await;
            }
            return Ok(None);
        };
        if let Some(dropped) = packet.read::<DropItemPacket>() {
            let ours = dropped
                .items
                .iter()
                .any(|item| self.ours(item.item_id, &item.name));
            return if ours {
                self.take(subscribe).await
            } else {
                Ok(None)
            };
        }
        let added = packet.read::<AddItemsPacket>().is_some_and(|added| {
            added
                .items
                .iter()
                .any(|item| self.ours(item.item_id, &item.name))
        });
        let picked_up = packet
            .read::<GetDropPacket>()
            .is_some_and(|reply| reply.success && self.ours(reply.item_id, &reply.name));
        if added || picked_up {
            self.recount()
        } else {
            Ok(None)
        }
    }
}

struct Farming<'a, L, S> {
    loader: &'a L,
    subscribe: &'a S,
    counter_attacks: &'a CounterAttacks,
    goal: &'a Goal<'a>,
    start: &'a str,
    interval: Duration,
    priority: &'a [MonsterQuery],
}

impl<L: Loader, S: Fn(fn(&Event) -> bool) -> Subscription> Farming<'_, L, S> {
    async fn round(&self, fighter: &mut Fighter) -> Result<Option<Farmed>, CallError> {
        let (loader, goal) = (self.loader, self.goal);
        if goal.search == TargetSearch::Cell && !self.at_start()? {
            return self.recover().await;
        }
        let changes = || (self.subscribe)(target_changes);
        let prey = match wait_for_target(loader, changes(), goal.monster, goal.search).await? {
            Sought::Found { here, prey } if prey.cell.eq_ignore_ascii_case(&here) => prey,
            Sought::Found { prey, .. } => {
                if !player::jump(loader, &prey.cell, None, true).await? {
                    return Ok(Some(Farmed::Interrupted));
                }
                match wait_for_target(loader, changes(), goal.monster, TargetSearch::Cell).await? {
                    Sought::Found { prey, .. } => prey,
                    Sought::Absent | Sought::Moved => return Ok(None),
                    Sought::OutOfGame => return Ok(Some(Farmed::Interrupted)),
                }
            }
            Sought::Absent => return Ok(Some(Farmed::Gone)),
            Sought::Moved => return self.recover().await,
            Sought::OutOfGame => return Ok(Some(Farmed::Interrupted)),
        };
        let killed = fight(
            loader,
            self.subscribe,
            self.counter_attacks,
            prey.mon_map_id,
            fighter,
            self.interval,
            self.priority,
        )
        .await?;
        if killed {
            Ok(None)
        } else {
            self.recover().await
        }
    }

    async fn recover(&self) -> Result<Option<Farmed>, CallError> {
        let loader = self.loader;
        loader.moves().calm().await;
        if !auth::in_game(loader)? || !player::respawned(loader).await? {
            return Ok(Some(Farmed::Interrupted));
        }
        let back = match self.goal.search {
            TargetSearch::Map { .. } => true,
            TargetSearch::Cell => {
                self.at_start()? || player::jump(loader, self.start, None, false).await?
            }
        };
        Ok((!back).then_some(Farmed::Interrupted))
    }

    fn at_start(&self) -> Result<bool, CallError> {
        Ok(bridge::player::get_cell(self.loader)?
            .is_some_and(|cell| cell.eq_ignore_ascii_case(self.start)))
    }
}

fn wanted(
    loader: &impl Loader,
    counter_attacks: &CounterAttacks,
    id: f64,
    priority: &[MonsterQuery],
) -> Result<Option<f64>, CallError> {
    Ok(
        world::first_available_mon_map_id(loader, priority, |other| {
            !counter_attacks.countering(other)
        })?
        .or_else(|| (!counter_attacks.countering(id)).then_some(id)),
    )
}

async fn fight(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    counter_attacks: &CounterAttacks,
    id: f64,
    fighter: &mut Fighter,
    interval: Duration,
    priority: &[MonsterQuery],
) -> Result<bool, CallError> {
    let fights = Packets::<CtPacket>::subscribe(subscribe);
    let mut calm = loader.moves().calm().await;
    let Some(cell) = bridge::player::get_cell(loader)? else {
        return Ok(false);
    };
    let mut first_attack = true;
    loop {
        if calm.broken() {
            return Ok(false);
        }
        fighter.prepare(subscribe);
        let in_cell = match wanted(loader, counter_attacks, id, priority)? {
            Some(wanted) => fighter.engage(
                loader,
                &cell,
                wanted,
                std::mem::take(&mut first_attack),
                counter_attacks,
            )?,
            None => bridge::player::is_in_game_at(loader, Some(&cell))?,
        };
        if !in_cell {
            return Ok(false);
        }
        let tick = sleep(interval);
        pin!(tick);
        loop {
            select! {
                () = calm.breaks() => return Ok(false),
                event = fights.next() => match event {
                    Ok(packet) if packet.killed(id) => return Ok(true),
                    Ok(_) => {}
                    Err(Interruption::Lagged) => if !bridge::world::is_monster_available(loader, id)? {
                        return Ok(true);
                    },
                    Err(Interruption::Disconnected) => return Ok(false),
                },
                () = fighter.listen(loader, subscribe) => {}
                () = &mut tick => break,
            }
        }
    }
}

struct Engaged<'a, L: Loader>(&'a L, Option<&'a Session>);

impl<L: Loader> Drop for Engaged<'_, L> {
    fn drop(&mut self) {
        if self.1.is_some_and(|session| session.ended.get()) {
            return;
        }
        if let Err(error) = bridge::combat::cancel_target(self.0) {
            tracing::debug!(%error, "couldn't cancel the target of an interrupted kill");
        }
    }
}

pub(crate) fn selector(key: &str, value: Value) -> Value {
    Value::Object([(key.to_owned(), value)].into())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use tokio::time::{Instant, advance, timeout};

    use super::*;
    use crate::{
        bridge::{Event, Events},
        domain::{
            counter_attack::Signal,
            profiles::Profile,
            testing::{FakeLoader, readiness},
        },
    };

    use crate::domain::state::TabState;

    struct Game(FakeLoader, TabState);

    impl Loader for Game {
        fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, CallError> {
            self.0.call(callback, args)
        }

        fn moves(&self) -> &bridge::Moves {
            self.0.moves()
        }

        fn state(&self) -> Option<&TabState> {
            Some(&self.1)
        }
    }

    struct Monster {
        id: f64,
        name: &'static str,
        hp: u32,
    }

    #[derive(Default)]
    struct Fight {
        map: &'static str,
        cells: &'static [&'static str],
        cell: &'static str,
        monsters: Vec<Monster>,
        unloaded_clip: Option<f64>,
        target: Option<f64>,
        in_game_until: Option<Instant>,
        cooling_until: Option<Instant>,
        drop_target_after_first_cast: bool,
        leave_after_first_cast: bool,
        flood_after_death: bool,
        slotted: Option<f64>,
        taken_on_cast: Option<&'static str>,
        cast: Vec<i32>,
        snapshots: Vec<(bool, bool, bool)>,
        sun_heat: bool,
        attacked: Vec<f64>,
        held: i32,
        max_stack: i32,
        dropped_by: Vec<f64>,
        temp: bool,
        waiting: bool,
        bag_full: bool,
        transfer_lock: u32,
        loading: bool,
        lair: &'static str,
        ally: &'static str,
    }

    impl Fight {
        fn lair(&self) -> &'static str {
            if self.lair.is_empty() {
                "r2"
            } else {
                self.lair
            }
        }

        fn in_game(&self) -> bool {
            self.in_game_until
                .is_none_or(|until| Instant::now() < until)
        }

        fn cooldown(&self) -> f64 {
            self.cooling_until.map_or(0.0, |until| {
                until.saturating_duration_since(Instant::now()).as_millis() as f64
            })
        }
    }

    fn number(value: f64) -> Value {
        Value::Number(value)
    }

    fn row(fields: &[(&str, Value)]) -> Value {
        Value::Object(
            fields
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn selected(selector: &Value) -> f64 {
        match selector {
            Value::Object(fields) => match fields.get("monsterMapId") {
                Some(Value::Number(id)) => *id,
                _ => panic!("the selector names a monster by id: {fields:?}"),
            },
            other => panic!("not a selector: {other:?}"),
        }
    }

    fn struck(id: f64, state: u8) -> Event {
        Event::ExtensionResponse {
            packet: format!(
                r#"{{"type":"json","dataObj":{{"cmd":"ct","m":{{"{id}":{{"intState":{state}}}}}}}}}"#
            ).into(),
        }
    }

    fn json_packet(data: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: serde_json::json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        }
    }

    fn tooth(cmd: &str, temp: bool) -> Event {
        json_packet(serde_json::json!({
            "cmd": cmd,
            "items": { "7": { "ItemID": 7, "sName": "Frog Tooth", "iQty": 1, "bTemp": u8::from(temp) } },
        }))
    }

    fn another_tooth() -> Event {
        json_packet(serde_json::json!({ "cmd": "addItems", "items": { "7": { "iQty": 1 } } }))
    }

    fn respawned(id: u32) -> Event {
        Event::ExtensionResponse {
            packet: format!(r#"{{"type":"str","dataObj":["respawnMon","-1","{id}"]}}"#).into(),
        }
    }

    fn fighting(fight: Fight) -> (FakeLoader, Rc<RefCell<Fight>>, Rc<Events>) {
        let fight = Rc::new(RefCell::new(fight));
        let events = Rc::new(Events::default());
        let state = fight.clone();
        let publisher = events.clone();
        let loader = FakeLoader::new(move |callback, args| {
            let mut fight = state.borrow_mut();
            Ok(match callback {
                "auth.isLoggedIn" | "player.hasAvatar" => Value::Bool(fight.in_game()),
                "player.getReadiness" => {
                    readiness(fight.in_game(), fight.in_game(), fight.in_game())
                }
                "player.getMap" => Value::String(fight.map.into()),
                "player.getCell" => Value::String(fight.cell.into()),
                "player.isInGameAt" => {
                    Value::Bool(fight.in_game() && args == [Value::String(fight.cell.into())])
                }
                "player.getPad" => Value::String("Spawn".into()),
                "player.getHp" => number(100.0),
                "player.getState" => number(if fight.target.is_some() { 2.0 } else { 1.0 }),
                "world.isActionAvailable" => {
                    let locked = fight.transfer_lock > 0;
                    fight.transfer_lock = fight.transfer_lock.saturating_sub(1);
                    Value::Bool(!locked)
                }
                "flash.isNull" => Value::Bool(false),
                "player.goToPlayer" => {
                    (fight.map, fight.cells, fight.cell) = ("yulgar", &[], "Enter");
                    publisher.publish(&json_packet(
                        serde_json::json!({ "cmd": "moveToArea", "strMapName": "yulgar" }),
                    ));
                    Value::Null
                }
                "players.get" => row(&[
                    ("username", Value::String("Ally".into())),
                    ("userId", number(2.0)),
                    (
                        "cell",
                        Value::String(
                            if fight.ally.is_empty() {
                                "Enter"
                            } else {
                                fight.ally
                            }
                            .into(),
                        ),
                    ),
                ]),
                "world.setSpawnPoint" => Value::Null,
                "player.joinMap" => {
                    assert_eq!(args[0], Value::String("yulgar".into()));
                    (fight.map, fight.cells, fight.cell) = ("yulgar", &[], "Enter");
                    publisher.publish(&json_packet(
                        serde_json::json!({ "cmd": "moveToArea", "strMapName": "yulgar" }),
                    ));
                    Value::Null
                }
                "world.getCells" => Value::List(
                    match fight.cells {
                        [] => &["Enter", "r2"],
                        cells => cells,
                    }
                    .iter()
                    .map(|cell| Value::String((*cell).into()))
                    .collect(),
                ),
                "player.jump" => {
                    fight.cell = if args[0] == Value::String("r2".into()) {
                        "r2"
                    } else {
                        "Enter"
                    };
                    Value::Null
                }
                "world.isCellReady" => {
                    Value::Bool(!fight.loading && args[0] == Value::String(fight.cell.into()))
                }
                "items.locate" => row(&[
                    ("temp", number(0.0)),
                    ("inventory", number(f64::from(fight.held))),
                    ("house", number(0.0)),
                    ("bank", number(0.0)),
                    ("quantity", number(f64::from(fight.held))),
                    ("maxStack", number(f64::from(fight.max_stack))),
                ]),
                "items.held" => row(&[
                    ("quantity", number(f64::from(fight.held))),
                    ("maxStack", number(f64::from(fight.max_stack))),
                ]),
                "drops.getItem" if fight.waiting => row(&[
                    ("itemId", number(7.0)),
                    ("name", Value::String("Frog Tooth".into())),
                ]),
                "drops.getItem" => Value::Null,
                "drops.accept" if fight.waiting && !fight.bag_full => {
                    fight.waiting = false;
                    fight.held += 1;
                    publisher.publish(&json_packet(
                        serde_json::json!({ "cmd": "getDrop", "ItemID": 7, "bSuccess": 1 }),
                    ));
                    number(7.0)
                }
                "drops.accept" => number(0.0),
                "world.getMonsters" | "world.findMonsters" => Value::List(
                    fight
                        .monsters
                        .iter()
                        .filter(|_| match args.first() {
                            Some(Value::Null) => true,
                            Some(Value::String(cell)) => fight.lair().eq_ignore_ascii_case(cell),
                            _ => panic!("unexpected monster scope {args:?}"),
                        })
                        .map(|monster| {
                            row(&[
                                ("monMapId", number(monster.id)),
                                ("name", Value::String(monster.name.into())),
                                ("cell", Value::String(fight.lair().into())),
                                ("hp", number(f64::from(monster.hp))),
                                ("state", number(if monster.hp > 0 { 1.0 } else { 0.0 })),
                                (
                                    "available",
                                    Value::Bool(
                                        monster.hp > 0 && fight.unloaded_clip != Some(monster.id),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
                "world.getAvailableMonstersHere" => Value::List(
                    fight
                        .monsters
                        .iter()
                        .filter(|monster| {
                            fight.cell == fight.lair()
                                && monster.hp > 0
                                && fight.unloaded_clip != Some(monster.id)
                        })
                        .map(|monster| {
                            row(&[
                                ("monMapId", number(monster.id)),
                                ("name", Value::String(monster.name.into())),
                            ])
                        })
                        .collect(),
                ),
                "combat.attackMonster" => {
                    let id = selected(&args[0]);
                    fight.attacked.push(id);
                    let alive = fight.monsters.iter().any(|m| m.id == id && m.hp > 0);
                    if alive {
                        fight.target = Some(id);
                    }
                    Value::Bool(alive)
                }
                "combat.getTarget" => match fight.target {
                    Some(id) => row(&[
                        ("type", Value::String("monster".into())),
                        ("monMapId", number(id)),
                    ]),
                    None => Value::Null,
                },
                "combat.cancelTarget" => {
                    fight.target = None;
                    Value::Null
                }
                "combat.cancelAutoAttack" => Value::Null,
                "world.isMonsterAvailable" => {
                    let [Value::Number(id)] = args else {
                        panic!("isMonsterAvailable needs an id: {args:?}");
                    };
                    let alive = fight.monsters.iter().any(|m| m.id == *id && m.hp > 0);
                    Value::Bool(fight.cell == fight.lair() && alive)
                }
                "combat.getSkillCooldownRemaining" => number(fight.cooldown()),
                "combat.engageMonster" => {
                    let [
                        Value::String(cell),
                        Value::Number(id),
                        Value::Bool(first),
                        Value::Bool(player),
                        Value::Bool(target),
                        Value::Bool(allies),
                    ] = args
                    else {
                        panic!("unexpected fight request: {args:?}");
                    };
                    if !fight.in_game() || cell != fight.cell {
                        return Ok(row(&[("interrupted", Value::Bool(true))]));
                    }
                    if *first || fight.target != Some(*id) {
                        fight.attacked.push(*id);
                        if !fight.monsters.iter().any(|m| m.id == *id && m.hp > 0) {
                            return Ok(Value::Null);
                        }
                        fight.target = Some(*id);
                    }
                    fight.snapshots.push((*player, *target, *allies));
                    let skill = row(&[
                        ("cooldown", number(fight.cooldown())),
                        ("castable", Value::Bool(true)),
                    ]);
                    let auras = if *player && fight.sun_heat {
                        vec![row(&[("name", Value::String("Sun's Heat".into()))])]
                    } else {
                        vec![]
                    };
                    row(&[
                        ("skills", Value::List(vec![skill; 6])),
                        ("auras", Value::List(auras)),
                    ])
                }
                "player.getAuras" => Value::List(Vec::new()),
                "combat.getConsumableSkillItem" => fight.slotted.map_or(Value::Null, |id| {
                    row(&[("itemId", number(id)), ("ready", Value::Bool(true))])
                }),
                "combat.useSkill" => {
                    let Value::String(skill) = &args[0] else {
                        panic!("useSkill needs a skill: {args:?}");
                    };
                    if fight.cooldown() > 0.0 {
                        return Ok(Value::Bool(false));
                    }
                    if args[1] != Value::Null {
                        fight.target = Some(selected(&args[1]));
                    }
                    fight.cast.push(skill.parse().unwrap());
                    if let (Some(items), "5") = (fight.taken_on_cast, skill.as_str()) {
                        publisher.publish(&Event::ExtensionResponse {
                            packet: format!(
                                r#"{{"type":"json","dataObj":{{"cmd":"turnIn","sItems":"{items}"}}}}"#
                            ).into(),
                        });
                    }
                    publisher.publish(&struck(1.0, 0));
                    let target = fight.target;
                    if let Some(monster) = fight.monsters.iter_mut().find(|m| Some(m.id) == target)
                    {
                        monster.hp = monster.hp.saturating_sub(1);
                        let (id, dead) = (monster.id, monster.hp == 0);
                        publisher.publish(&struck(id, u8::from(!dead)));
                        if dead && fight.dropped_by.contains(&id) {
                            if !fight.temp {
                                fight.waiting = true;
                                publisher.publish(&tooth("dropItem", false));
                            } else if fight.held > 0 {
                                fight.held += 1;
                                publisher.publish(&another_tooth());
                            } else {
                                fight.held += 1;
                                publisher.publish(&tooth("addItems", true));
                            }
                        }
                        if dead && fight.flood_after_death {
                            for _ in 0..300 {
                                publisher.publish(&struck(3.0, 1));
                            }
                        }
                    }
                    if fight.cast.len() == 1 {
                        if fight.drop_target_after_first_cast {
                            fight.target = None;
                        }
                        if fight.leave_after_first_cast {
                            fight.cell = "Enter";
                        }
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, fight, events)
    }

    fn frogzards() -> Vec<Monster> {
        vec![
            Monster {
                id: 1.0,
                name: "Frogzard",
                hp: 0,
            },
            Monster {
                id: 2.0,
                name: "Frogzard",
                hp: 3,
            },
            Monster {
                id: 3.0,
                name: "Slime",
                hp: 5,
            },
        ]
    }

    fn named(name: &str) -> MonsterQuery {
        MonsterQuery::Name(name.into())
    }

    #[tokio::test(start_paused = true)]
    async fn kill_fights_a_live_monster_of_that_name_until_it_dies() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            drop_target_after_first_cast: true,
            ..Fight::default()
        });
        let started = Instant::now();
        assert_eq!(
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &CounterAttacks::default(),
                &named("frogzard"),
                Fighter::fixed(Profile::generic()),
                Duration::from_millis(700),
                &[],
            )
            .await,
            Ok(true)
        );
        assert_eq!(started.elapsed(), Duration::from_millis(1400));
        let fight = fight.borrow();
        assert_eq!(fight.cast, [1, 2, 3]);
        assert_eq!(fight.attacked, [2.0, 2.0]);
        assert_eq!(fight.monsters[1].hp, 0);
        assert_eq!(fight.monsters[2].hp, 5);
        assert_eq!(loader.count("combat.cancelTarget"), 0);
        assert_eq!(loader.count("world.isMonsterAvailable"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn kill_fights_priority_targets_first_with_the_given_skills() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        assert_eq!(
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &CounterAttacks::default(),
                &named("Frogzard"),
                Fighter::fixed(Profile::from_skills(&[Skill(3), Skill(1)])),
                TICK,
                &[named("Dragon"), named("Slime")],
            )
            .await,
            Ok(true)
        );
        let fight = fight.borrow();
        assert_eq!(fight.attacked, [3.0, 2.0]);
        assert_eq!(fight.cast, [3, 1, 3, 1, 3, 1, 3, 1]);
        assert_eq!((fight.monsters[1].hp, fight.monsters[2].hp), (0, 0));
    }

    #[test]
    fn sparse_combat_updates_report_only_unambiguous_deaths() {
        for cmd in ["ct", "cb"] {
            let Event::ExtensionResponse { packet } = json_packet(serde_json::json!({
                "cmd": cmd, "m": {
                    "1": null, "2": {}, "3": {"intMP": 0},
                    "4": {"intHP": "0"}, "5": {"intState": "0"},
                    "6": {"intHP": 0, "intState": 2},
                    "7": {"intState": 0, "intHP": 100},
                    "8": {"intHP": 0, "intState": "0"},
                    "9": {"intHP": null, "intState": "unknown"}
                }
            })) else {
                unreachable!()
            };
            assert_eq!(packet.read::<CtPacket>().unwrap().deaths(), [4, 5, 8]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_death_lost_to_a_flood_of_packets_still_ends_the_kill() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            flood_after_death: true,
            ..Fight::default()
        });
        let frogzard = named("Frogzard");
        let counter_attacks = CounterAttacks::default();
        let killed = timeout(
            Duration::from_secs(5),
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &counter_attacks,
                &frogzard,
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            ),
        );
        assert_eq!(killed.await, Ok(Ok(true)));
        assert_eq!(fight.borrow().cast, [1, 2, 3]);
    }

    #[tokio::test(start_paused = true)]
    async fn kill_fails_immediately_when_no_match_exists_in_the_cell() {
        let (game, fight, events) = fighting(Fight {
            cell: "Enter",
            monsters: frogzards(),
            ..Fight::default()
        });
        let loader = FakeLoader::new(move |callback, args| {
            if callback == "world.findMonsters" {
                assert_eq!(args.first(), Some(&Value::String("Enter".into())));
            }
            game.call(callback, args.to_vec())
        });
        assert_eq!(
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &CounterAttacks::default(),
                &named("Frogzard"),
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            )
            .await,
            Ok(false)
        );
        assert_eq!(loader.count("world.findMonsters"), 1);
        assert_eq!(loader.count("world.getMonsters"), 0);
        assert!(fight.borrow().cast.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn kill_waits_without_loader_calls_until_the_match_is_attackable() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            unloaded_clip: Some(1.0),
            ..Fight::default()
        });
        let counter_attacks = CounterAttacks::default();
        let prey = MonsterQuery::MonMapId { mon_map_id: 1.0 };
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &prey,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(TICK, &mut kill).await.is_err());
        let calls = loader.total_calls();
        events.publish(&respawned(2));
        events.publish(&struck(2.0, 1));
        assert!(timeout(Duration::from_secs(10), &mut kill).await.is_err());
        assert_eq!(loader.total_calls(), calls);
        assert!(fight.borrow().attacked.is_empty());

        fight.borrow_mut().monsters[0].hp = 1;
        events.publish(&respawned(1));
        assert!(timeout(TICK, &mut kill).await.is_err());
        assert!(fight.borrow().attacked.is_empty());

        fight.borrow_mut().unloaded_clip = None;
        events.publish(&Event::ExtensionResponse {
            packet: r#"{"type":"str","dataObj":["mtls","-1","1","intState:1"]}"#.into(),
        });
        assert_eq!(timeout(TICK / 4, &mut kill).await.unwrap(), Ok(true));
        assert_eq!(fight.borrow().attacked, [1.0]);
    }

    #[tokio::test(start_paused = true)]
    async fn kill_attacks_once_a_live_match_finishes_loading_its_clip() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            unloaded_clip: Some(2.0),
            ..Fight::default()
        });
        let counter_attacks = CounterAttacks::default();
        let prey = MonsterQuery::MonMapId { mon_map_id: 2.0 };
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &prey,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        for _ in 0..6 {
            assert!(timeout(TICK / 2, &mut kill).await.is_err());
            events.publish(&struck(3.0, 1));
        }
        assert!(fight.borrow().attacked.is_empty());

        fight.borrow_mut().unloaded_clip = None;
        let mut killed = None;
        for _ in 0..12 {
            if let Ok(result) = timeout(TICK / 2, &mut kill).await {
                killed = Some(result);
                break;
            }
            events.publish(&struck(3.0, 1));
        }
        assert_eq!(killed, Some(Ok(true)));
        assert_eq!(fight.borrow().attacked, [2.0]);
    }

    #[tokio::test(start_paused = true)]
    async fn kill_ends_its_respawn_wait_on_cell_change_or_logout() {
        for event in [
            Event::Connection {
                status: "OnConnectionLost".into(),
            },
            Event::SmartFoxDebug {
                line: "[Sending - STR]: %xt%zm%moveToCell%1%Enter%Spawn%".into(),
            },
        ] {
            let (loader, fight, events) = fighting(Fight {
                cell: "r2",
                monsters: frogzards(),
                ..Fight::default()
            });
            let counter_attacks = CounterAttacks::default();
            let prey = MonsterQuery::MonMapId { mon_map_id: 1.0 };
            let kill = kill(
                &loader,
                |wants| events.subscribe(wants),
                &counter_attacks,
                &prey,
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            );
            pin!(kill);
            assert!(timeout(TICK, &mut kill).await.is_err());

            match event {
                Event::Connection { .. } => fight.borrow_mut().in_game_until = Some(Instant::now()),
                _ => fight.borrow_mut().cell = "Enter",
            }
            events.publish(&event);
            assert_eq!(timeout(TICK, &mut kill).await.unwrap(), Ok(false));
            assert!(fight.borrow().attacked.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn hunt_rechecks_for_a_dead_match_after_feed_lag() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let prey = MonsterQuery::MonMapId { mon_map_id: 1.0 };
        let hunt = hunt(&loader, |wants| events.subscribe(wants), &prey, true);
        pin!(hunt);
        assert!(timeout(TICK, &mut hunt).await.is_err());

        fight.borrow_mut().monsters[0].hp = 1;
        for _ in 0..300 {
            events.publish(&respawned(2));
        }
        assert_eq!(
            timeout(TICK, &mut hunt)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .mon_map_id,
            1.0
        );
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_the_cell_before_the_monster_dies_fails_the_kill() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            leave_after_first_cast: true,
            ..Fight::default()
        });
        assert_eq!(
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &CounterAttacks::default(),
                &named("Frogzard"),
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            )
            .await,
            Ok(false)
        );
        assert_eq!(fight.borrow().cast, [1]);
    }

    #[tokio::test(start_paused = true)]
    async fn interrupting_a_kill_drops_its_target() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let counter_attacks = CounterAttacks::default();
        let interrupted = timeout(
            TICK,
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &counter_attacks,
                &MonsterQuery::MonMapId { mon_map_id: 3.0 },
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            ),
        );
        assert!(interrupted.await.is_err());
        let fight = fight.borrow();
        assert!(!fight.cast.is_empty());
        assert_eq!(fight.target, None);
    }

    fn turn_ins() -> Packets<TurnInPacket> {
        Packets::subscribe(|wants| Events::default().subscribe(wants))
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_until_ready_casts_once_the_cooldown_ends() {
        let cooldown = Duration::from_millis(2500);
        let (loader, fight, _) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            target: Some(2.0),
            cooling_until: Some(Instant::now() + cooldown),
            ..Fight::default()
        });
        let skill = Skill(2);
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &CounterAttacks::default(),
                skill,
                None,
                false,
                false
            )
            .await,
            Ok(false)
        );
        let started = Instant::now();
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &CounterAttacks::default(),
                skill,
                None,
                false,
                true
            )
            .await,
            Ok(true)
        );
        assert_eq!(started.elapsed(), cooldown);
        assert_eq!(fight.borrow().cast, [2]);
    }

    #[tokio::test(start_paused = true)]
    async fn logging_out_while_waiting_gives_up_without_casting() {
        let (loader, fight, _) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            target: Some(2.0),
            in_game_until: Some(Instant::now() + Duration::from_secs(1)),
            cooling_until: Some(Instant::now() + Duration::from_secs(2)),
            ..Fight::default()
        });
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &CounterAttacks::default(),
                Skill(1),
                None,
                false,
                true
            )
            .await,
            Ok(false)
        );
        assert!(fight.borrow().cast.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_aimed_at_a_monster_targets_a_live_one_or_is_not_used() {
        let (loader, fight, _) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let frogzard = named("Frogzard");
        let dragon = named("Dragon");
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &CounterAttacks::default(),
                Skill(1),
                Some(&dragon),
                false,
                false
            )
            .await,
            Ok(false)
        );
        assert!(fight.borrow().cast.is_empty());
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &CounterAttacks::default(),
                Skill(1),
                Some(&frogzard),
                false,
                false
            )
            .await,
            Ok(true)
        );
        assert_eq!(fight.borrow().target, Some(2.0));
    }

    #[tokio::test(start_paused = true)]
    async fn the_consumable_slot_finishes_when_the_server_takes_its_item() {
        for (slotted, taken, expected, cast) in [
            (Some(7539.0), Some("4:1,7539:1"), true, vec![5]),
            (Some(7539.0), Some("4:1"), false, vec![5]),
            (None, None, false, vec![]),
        ] {
            let (loader, fight, events) = fighting(Fight {
                cell: "r2",
                slotted,
                taken_on_cast: taken,
                ..Fight::default()
            });
            assert_eq!(
                use_skill(
                    &loader,
                    Packets::subscribe(|wants| events.subscribe(wants)),
                    &CounterAttacks::default(),
                    Skill(5),
                    None,
                    false,
                    false
                )
                .await,
                Ok(expected),
                "{slotted:?} {taken:?}"
            );
            assert_eq!(fight.borrow().cast, cast);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn hunting_jumps_to_a_cell_with_a_live_match() {
        let lair = [
            ("Frogzard", "r2", 0.0),
            ("Slime", "r2", 1.0),
            ("Frogzard", "r3", 1.0),
            ("Frogzard", "r4", 2.0),
            ("Frogzard", "r4", 1.0),
            ("Slime", "r3", 1.0),
        ];
        for (cell, query, most_matches, expected) in [
            ("r2", named("Frogzard"), false, Some(("r3", 3.0))),
            ("r3", named("Frogzard"), false, Some(("r3", 3.0))),
            ("r2", named("Frogzard"), true, Some(("r4", 4.0))),
            ("r3", named("Frogzard"), true, Some(("r4", 4.0))),
            ("r4", named("*"), true, Some(("r4", 4.0))),
            ("r3", named("*"), true, Some(("r3", 3.0))),
            ("r2", named("Dragon"), true, None),
        ] {
            let here = Rc::new(RefCell::new(cell.to_owned()));
            let state = here.clone();
            let loader = FakeLoader::new(move |callback, args| {
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "player.hasAvatar" => Value::Bool(true),
                    "player.getCell" => Value::String(state.borrow().clone()),
                    "player.isInGameAt" => {
                        Value::Bool(args == [Value::String(state.borrow().clone())])
                    }
                    "world.getCells" => Value::List(
                        ["Enter", "r2", "r3", "r4"]
                            .map(|cell| Value::String(cell.into()))
                            .to_vec(),
                    ),
                    "world.findMonsters" => Value::List(
                        lair.iter()
                            .zip(1..)
                            .map(|((name, cell, hp_state), id)| {
                                row(&[
                                    ("monMapId", number(f64::from(id))),
                                    ("name", Value::String((*name).into())),
                                    ("cell", Value::String((*cell).into())),
                                    ("state", number(*hp_state)),
                                    (
                                        "available",
                                        Value::Bool(*hp_state > 0.0 && *cell == *state.borrow()),
                                    ),
                                ])
                            })
                            .collect(),
                    ),
                    "player.jump" => {
                        let Value::String(cell) = &args[0] else {
                            panic!("jump needs a cell: {args:?}");
                        };
                        *state.borrow_mut() = cell.clone();
                        Value::Undefined
                    }
                    "flash.isNull" => Value::Bool(false),
                    "world.isCellReady" => {
                        Value::Bool(args[0] == Value::String(state.borrow().clone()))
                    }
                    other => panic!("unexpected call {other} {args:?}"),
                })
            });
            let events = Events::default();
            let hunted = hunt(
                &loader,
                |wants| events.subscribe(wants),
                &query,
                most_matches,
            )
            .await
            .unwrap();
            assert_eq!(
                hunted.map(|monster| (here.borrow().clone(), monster.mon_map_id)),
                expected.map(|(cell, id)| (cell.to_owned(), id)),
                "from {cell} hunting {query:?}, most matches {most_matches}"
            );
            let jumped = expected.is_some_and(|(to, _)| to != cell);
            assert_eq!(
                loader.count("player.jump"),
                usize::from(jumped),
                "{query:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn exiting_combat_jumps_to_cells_without_aggressive_monsters_until_idle() {
        struct Case {
            here: &'static str,
            state: f64,
            aggressive: &'static [&'static str],
            calm: &'static [&'static str],
            reaggro: &'static [&'static str],
            dies_after: Option<usize>,
            logs_out_after: Option<usize>,
            left: bool,
            jumps: &'static [(&'static str, &'static str)],
        }
        let (dead, idle, fighting) = (0.0, 1.0, 2.0);
        let fight = Case {
            here: "r2",
            state: fighting,
            aggressive: &["r1"],
            calm: &[],
            reaggro: &[],
            dies_after: None,
            logs_out_after: None,
            left: true,
            jumps: &[],
        };
        for case in [
            Case {
                state: idle,
                ..fight
            },
            Case {
                state: dead,
                left: false,
                ..fight
            },
            Case {
                here: "r3",
                calm: &["r3"],
                jumps: &[("r3", "Left")],
                ..fight
            },
            Case {
                calm: &["r2"],
                jumps: &[("Enter", "Spawn"), ("r3", "Spawn"), ("r2", "Left")],
                ..fight
            },
            Case {
                here: "r1",
                calm: &["Enter", "r1"],
                jumps: &[("Enter", "Spawn")],
                ..fight
            },
            Case {
                calm: &["Enter", "r3"],
                reaggro: &["Enter"],
                jumps: &[("Enter", "Spawn"), ("r3", "Spawn")],
                ..fight
            },
            Case {
                aggressive: &["r1", "r3", "r4"],
                dies_after: Some(3),
                left: false,
                jumps: &[("Enter", "Spawn"), ("r2", "Left"), ("Enter", "Spawn")],
                ..fight
            },
            Case {
                logs_out_after: Some(2),
                left: false,
                jumps: &[("Enter", "Spawn"), ("r3", "Spawn")],
                ..fight
            },
            Case {
                aggressive: &["Enter", "r1", "r2", "r3", "r4"],
                left: false,
                ..fight
            },
        ] {
            let Case {
                here,
                state,
                aggressive,
                calm,
                reaggro,
                dies_after,
                logs_out_after,
                left,
                jumps,
            } = case;
            let at = Rc::new(RefCell::new((here.to_owned(), None::<Instant>, 0)));
            let jumped = Rc::new(RefCell::new(Vec::new()));
            let (state_at, jumps_seen) = (at.clone(), jumped.clone());
            let loader = FakeLoader::new(move |callback, args| {
                let mut at = state_at.borrow_mut();
                let died = dies_after.is_some_and(|after| at.2 >= after);
                let logged_out = logs_out_after.is_some_and(|after| at.2 >= after);
                if logged_out && matches!(callback, "player.getState" | "player.getHp") {
                    return Err(CallError::Threw {
                        callback,
                        message: "myAvatar is null".into(),
                    });
                }
                Ok(match callback {
                    "auth.isLoggedIn" | "player.hasAvatar" => Value::Bool(!logged_out),
                    "player.getReadiness" => readiness(!logged_out, true, true),
                    "player.getCell" => Value::String(at.0.clone()),
                    "player.isInGameAt" => {
                        Value::Bool(!logged_out && args == [Value::String(at.0.clone())])
                    }
                    "player.getPad" => Value::String("Left".into()),
                    "player.getHp" => number(if died { 0.0 } else { 100.0 }),
                    "player.getState" => number(match at.1 {
                        _ if died => dead,
                        None => state,
                        Some(since)
                            if reaggro.contains(&at.0.as_str())
                                && since.elapsed() >= Duration::from_millis(200) =>
                        {
                            fighting
                        }
                        Some(_) if calm.contains(&at.0.as_str()) => idle,
                        Some(_) => fighting,
                    }),
                    "world.getCells" => Value::List(
                        ["Enter", "Blank", "r1", "r2", "r3", "r4"]
                            .map(|cell| Value::String(cell.into()))
                            .to_vec(),
                    ),
                    "world.getMonsters" => Value::List(
                        ["r2", "r4"]
                            .into_iter()
                            .map(|cell| (cell, false))
                            .chain(aggressive.iter().map(|cell| (*cell, true)))
                            .zip(1..)
                            .map(|((cell, aggressive), id)| {
                                row(&[
                                    ("monMapId", number(f64::from(id))),
                                    ("cell", Value::String(cell.into())),
                                    ("aggressive", Value::Bool(aggressive)),
                                ])
                            })
                            .collect(),
                    ),
                    "combat.cancelAutoAttack" | "combat.cancelTarget" => Value::Null,
                    "player.jump" => {
                        let [Value::String(cell), Value::String(pad)] = args else {
                            panic!("jump needs a cell and pad: {args:?}");
                        };
                        jumps_seen.borrow_mut().push((cell.clone(), pad.clone()));
                        *at = (cell.clone(), Some(Instant::now()), at.2 + 1);
                        Value::Undefined
                    }
                    "world.isCellReady" => Value::Bool(args[0] == Value::String(at.0.clone())),
                    other => panic!("unexpected call {other} {args:?}"),
                })
            });
            let expected: Vec<_> = jumps
                .iter()
                .map(|(cell, pad)| ((*cell).to_owned(), (*pad).to_owned()))
                .collect();
            assert_eq!(exit(&loader).await, Ok(left), "{expected:?}");
            assert_eq!(*jumped.borrow(), expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn exiting_combat_gives_up_after_ten_seconds() {
        let loader = FakeLoader::new(|callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.hasAvatar" => Value::Bool(true),
                "player.getState" => number(2.0),
                "player.getHp" => number(100.0),
                "player.getCell" => Value::String("r2".into()),
                "player.getPad" => Value::String("Left".into()),
                "world.getCells" => Value::List(vec![
                    Value::String("Enter".into()),
                    Value::String("r2".into()),
                ]),
                "world.getMonsters" => Value::List(Vec::new()),
                "combat.cancelAutoAttack" | "combat.cancelTarget" | "player.jump" => Value::Null,
                "world.isCellReady" => Value::Bool(true),
                other => panic!("unexpected call {other}"),
            })
        });
        let started = Instant::now();
        assert_eq!(exit(&loader).await, Ok(false));
        assert_eq!(started.elapsed(), Duration::from_secs(10));
    }

    fn countering(ids: &[i32]) -> CounterAttacks {
        let counter_attacks = CounterAttacks::default();
        for id in ids {
            counter_attacks.apply(Signal::Begin {
                mon_map_id: *id,
                lasts: Duration::from_secs(7),
            });
        }
        counter_attacks
    }

    #[tokio::test(start_paused = true)]
    async fn kill_passes_over_a_countering_priority_target() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        assert_eq!(
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &countering(&[3]),
                &named("Frogzard"),
                Fighter::fixed(Profile::generic()),
                TICK,
                &[named("Slime")],
            )
            .await,
            Ok(true)
        );
        let fight = fight.borrow();
        assert_eq!(fight.attacked, [2.0]);
        assert_eq!(fight.monsters[2].hp, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn kill_waits_out_its_target_s_counter_before_attacking() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let counter_attacks = countering(&[2]);
        let frogzard = named("Frogzard");
        let kill = || {
            kill(
                &loader,
                |wants| events.subscribe(wants),
                &counter_attacks,
                &frogzard,
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            )
        };
        assert!(timeout(Duration::from_secs(6), kill()).await.is_err());
        assert!(fight.borrow().attacked.is_empty() && fight.borrow().cast.is_empty());
        assert_eq!(kill().await, Ok(true));
        assert_eq!(fight.borrow().cast, [1, 2, 3]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_countering_monster_is_neither_attacked_nor_hit_with_skills() {
        let (loader, fight, _) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            target: Some(2.0),
            ..Fight::default()
        });
        let counter_attacks = countering(&[2]);
        let frogzard = named("Frogzard");
        assert_eq!(
            attack(&loader, &counter_attacks, &frogzard).await,
            Ok(false)
        );
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &counter_attacks,
                Skill(1),
                None,
                false,
                false
            )
            .await,
            Ok(false)
        );
        assert_eq!(
            use_skill(
                &loader,
                turn_ins(),
                &counter_attacks,
                Skill(1),
                Some(&frogzard),
                false,
                false
            )
            .await,
            Ok(false)
        );
        let fight = fight.borrow();
        assert!(fight.attacked.is_empty() && fight.cast.is_empty());
    }

    fn frogzard_pack() -> Vec<Monster> {
        let frogzard = |id| Monster {
            id,
            name: "Frogzard",
            hp: 1,
        };
        vec![frogzard(1.0), frogzard(2.0), frogzard(3.0)]
    }

    async fn farm_teeth(
        loader: &FakeLoader,
        events: &Events,
        quantity: i32,
        search: TargetSearch,
    ) -> Result<Farmed, CallError> {
        let (monster, item) = (named("Frogzard"), ItemQuery::Name("frog tooth".into()));
        let counter_attacks = CounterAttacks::default();
        let farmed = farm(
            loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            Goal {
                monster: &monster,
                item: &item,
                quantity,
                search,
            },
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        timeout(Duration::from_secs(60), farmed)
            .await
            .expect("the farm should end")
    }

    const ROAM: TargetSearch = TargetSearch::Map {
        most_matches: false,
    };

    #[tokio::test(start_paused = true)]
    async fn a_relogin_discards_queued_loot_without_touching_the_next_avatar() {
        let (loader, state, events) = fighting(Fight {
            cell: "r2",
            monsters: sturdy_frogzard(),
            ..Fight::default()
        });
        let game = Game(loader, TabState::default());
        let (monster, item) = (named("Frogzard"), ItemQuery::Name("frog tooth".into()));
        let counters = CounterAttacks::default();
        let farming = farm(
            &game,
            |wants| events.subscribe(wants),
            &counters,
            Goal {
                monster: &monster,
                item: &item,
                quantity: 1,
                search: ROAM,
            },
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(farming);
        assert!(timeout(TICK / 4, &mut farming).await.is_err());
        let calls = game.0.total_calls();
        events.publish(&another_tooth());
        game.1.before_call("auth.login");
        state.borrow_mut().held = 1;
        assert_eq!(timeout(TICK, farming).await, Ok(Ok(Farmed::Interrupted)));
        assert_eq!(game.0.total_calls(), calls);
    }

    #[tokio::test]
    async fn named_farms_skip_unrelated_pickups_even_if_the_drop_was_not_observed() {
        let loader = FakeLoader::new(|callback, _| panic!("unexpected {callback}"));
        let item = ItemQuery::Name("Frog Tooth".into());
        let mut tally = Tally {
            loader: &loader,
            item: &item,
            wanted: 3,
            held: 1,
        };
        let unrelated = json_packet(
            serde_json::json!({"cmd":"getDrop","ItemID":19,"bSuccess":1,"sName":"Gem"}),
        );
        assert_eq!(
            tally.hear(Ok(unrelated), |_| unreachable!()).await,
            Ok(None)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn farming_counts_the_item_only_when_one_arrives() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzard_pack(),
            dropped_by: vec![2.0, 3.0],
            temp: true,
            ..Fight::default()
        });
        assert_eq!(
            farm_teeth(&loader, &events, 2, ROAM).await,
            Ok(Farmed::Held)
        );
        let fight = fight.borrow();
        assert_eq!(fight.held, 2);
        assert!(fight.monsters.iter().all(|monster| monster.hp == 0));
        assert_eq!(loader.count("items.locate"), 1);
        assert_eq!(loader.count("items.held"), 2);
        assert_eq!(loader.count("drops.accept"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn farming_stops_before_another_kill_once_the_goal_is_met() {
        for temp in [true, false] {
            let (loader, fight, events) = fighting(Fight {
                cell: "r2",
                monsters: frogzard_pack(),
                dropped_by: vec![1.0],
                temp,
                ..Fight::default()
            });
            assert_eq!(
                farm_teeth(&loader, &events, 1, ROAM).await,
                Ok(Farmed::Held),
                "temp {temp}"
            );
            let fight = fight.borrow();
            assert_eq!(fight.held, 1);
            assert_eq!(fight.attacked, [1.0], "temp {temp}");
            assert_eq!(loader.count("drops.accept"), usize::from(!temp));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn farming_ends_without_a_fight_when_it_cant_or_neednt_start() {
        let only_slimes = || {
            vec![Monster {
                id: 4.0,
                name: "Slime",
                hp: 1,
            }]
        };
        for (fight, quantity, outcome) in [
            (
                Fight {
                    held: 3,
                    ..Fight::default()
                },
                2,
                Farmed::Held,
            ),
            (
                Fight {
                    held: 1,
                    max_stack: 1,
                    ..Fight::default()
                },
                5,
                Farmed::Capped,
            ),
            (
                Fight {
                    waiting: true,
                    bag_full: true,
                    ..Fight::default()
                },
                1,
                Farmed::NoRoom,
            ),
            (
                Fight {
                    monsters: only_slimes(),
                    ..Fight::default()
                },
                1,
                Farmed::Gone,
            ),
        ] {
            let (loader, fight, events) = fighting(Fight {
                cell: "r2",
                monsters: if fight.monsters.is_empty() {
                    frogzard_pack()
                } else {
                    fight.monsters
                },
                ..fight
            });
            assert_eq!(
                farm_teeth(&loader, &events, quantity, ROAM).await,
                Ok(outcome)
            );
            assert!(fight.borrow().attacked.is_empty(), "{outcome:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn farming_in_one_cell_returns_to_it_after_being_moved() {
        let frogzard = |id, hp| Monster {
            id,
            name: "Frogzard",
            hp,
        };
        for monsters in [
            vec![frogzard(2.0, 2)],
            vec![frogzard(1.0, 1), frogzard(2.0, 1)],
        ] {
            let (loader, fight, events) = fighting(Fight {
                cell: "r2",
                monsters,
                dropped_by: vec![2.0],
                temp: true,
                leave_after_first_cast: true,
                ..Fight::default()
            });
            assert_eq!(
                farm_teeth(&loader, &events, 1, TargetSearch::Cell).await,
                Ok(Farmed::Held)
            );
            assert_eq!(fight.borrow().cell, "r2");
            assert_eq!(loader.count("player.jump"), 1);
        }
    }

    fn attacks_or_casts(calls: &[&str]) -> bool {
        calls.iter().any(|call| {
            matches!(
                *call,
                "combat.attackMonster" | "combat.engageMonster" | "combat.useSkill"
            )
        })
    }

    fn sturdy_frogzard() -> Vec<Monster> {
        vec![Monster {
            id: 2.0,
            name: "Frogzard",
            hp: 100,
        }]
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_that_begins_as_an_attack_is_due_ends_the_kill_first() {
        for due in 1..=8 {
            let (loader, _, events) = fighting(Fight {
                cell: "r2",
                monsters: sturdy_frogzard(),
                ..Fight::default()
            });
            let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
            let kill = kill(
                &loader,
                |wants| events.subscribe(wants),
                &counter_attacks,
                &frogzard,
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            );
            pin!(kill);
            assert!(timeout(TICK * due - TICK / 2, &mut kill).await.is_err());
            advance(TICK / 2).await;
            let begun = loader.total_calls();
            let _moving = loader.moves().begin();
            assert_eq!(kill.await, Ok(false), "attack {due}");
            let after = &loader.calls()[begun..];
            assert!(!attacks_or_casts(after), "attack {due}: {after:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_kill_asked_for_during_a_move_fights_where_the_move_lands() {
        let (loader, fight, events) = fighting(Fight {
            cell: "Enter",
            monsters: frogzards(),
            ..Fight::default()
        });
        let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let moving = loader.moves().begin();
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &frogzard,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(Duration::from_secs(5), &mut kill).await.is_err());
        assert_eq!(loader.total_calls(), 0);

        fight.borrow_mut().cell = "r2";
        drop(moving);
        assert_eq!(kill.await, Ok(true));
        assert_eq!(fight.borrow().attacked, [2.0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_fight_asked_for_during_a_move_waits_for_a_respawn_where_the_move_lands() {
        for hunting in [false, true] {
            let (loader, fight, events) = fighting(Fight {
                cell: "Enter",
                monsters: frogzards(),
                ..Fight::default()
            });
            let (counter_attacks, dead) = (
                CounterAttacks::default(),
                MonsterQuery::MonMapId { mon_map_id: 1.0 },
            );
            let subscribe = |wants| events.subscribe(wants);
            let moving = loader.moves().begin();
            let fought = async {
                if hunting {
                    let hunted = hunt(&loader, subscribe, &dead, false).await;
                    hunted.map(|prey| prey.is_some())
                } else {
                    kill(
                        &loader,
                        subscribe,
                        &counter_attacks,
                        &dead,
                        Fighter::fixed(Profile::generic()),
                        TICK,
                        &[],
                    )
                    .await
                }
            };
            pin!(fought);
            assert!(timeout(Duration::from_secs(5), &mut fought).await.is_err());

            fight.borrow_mut().cell = "r2";
            events.publish(&json_packet(
                serde_json::json!({ "cmd": "moveToArea", "strMapName": "yulgar" }),
            ));
            drop(moving);
            assert!(
                timeout(Duration::from_secs(5), &mut fought).await.is_err(),
                "hunting {hunting}"
            );

            fight.borrow_mut().monsters[0].hp = 1;
            events.publish(&respawned(1));
            assert_eq!(fought.await, Ok(true), "hunting {hunting}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_that_begins_during_a_hunts_own_jump_ends_the_hunt() {
        for finishes in [false, true] {
            let (loader, fight, events) = fighting(Fight {
                cell: "Enter",
                monsters: sturdy_frogzard(),
                loading: true,
                ..Fight::default()
            });
            let frogzard = named("Frogzard");
            let hunt = hunt(&loader, |wants| events.subscribe(wants), &frogzard, false);
            pin!(hunt);
            assert!(timeout(Duration::from_secs(1), &mut hunt).await.is_err());
            assert_eq!(loader.count("player.jump"), 1);

            let mut moving = Some(loader.moves().begin());
            if finishes {
                moving.take();
            }
            fight.borrow_mut().loading = false;
            assert_eq!(hunt.await, Ok(None), "finishes {finishes}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_ends_the_wait_for_a_respawn() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let (counter_attacks, dead) = (
            CounterAttacks::default(),
            MonsterQuery::MonMapId { mon_map_id: 1.0 },
        );
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &dead,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(Duration::from_secs(5), &mut kill).await.is_err());
        let moving = loader.moves().begin();
        assert_eq!(timeout(Duration::ZERO, &mut kill).await, Ok(Ok(false)));
        drop(moving);

        let hunt = hunt(&loader, |wants| events.subscribe(wants), &dead, false);
        pin!(hunt);
        assert!(timeout(Duration::from_secs(5), &mut hunt).await.is_err());
        let _moving = loader.moves().begin();
        assert_eq!(timeout(Duration::ZERO, &mut hunt).await, Ok(Ok(None)));
        assert!(fight.borrow().attacked.is_empty() && fight.borrow().cast.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_whose_cooldown_ends_during_a_move_is_cast_once_the_move_ends() {
        let (loader, fight, _) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            target: Some(2.0),
            cooling_until: Some(Instant::now() + Duration::from_millis(2500)),
            ..Fight::default()
        });
        let counter_attacks = CounterAttacks::default();
        let started = Instant::now();
        let moving = loader.moves().begin();
        let (cast, ()) = tokio::join!(
            use_skill(
                &loader,
                turn_ins(),
                &counter_attacks,
                Skill(2),
                None,
                false,
                true
            ),
            async {
                sleep(Duration::from_secs(4)).await;
                assert!(fight.borrow().cast.is_empty());
                drop(moving);
            },
        );
        assert_eq!(cast, Ok(true));
        assert_eq!(started.elapsed(), Duration::from_secs(4));
        assert_eq!(fight.borrow().cast, [2]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_attack_asked_for_during_a_move_targets_where_the_move_lands() {
        let (loader, fight, _) = fighting(Fight {
            cell: "Enter",
            monsters: frogzards(),
            ..Fight::default()
        });
        let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let moving = loader.moves().begin();
        let attack = attack(&loader, &counter_attacks, &frogzard);
        pin!(attack);
        assert!(timeout(Duration::from_secs(5), &mut attack).await.is_err());
        assert_eq!(loader.total_calls(), 0);

        fight.borrow_mut().cell = "r2";
        drop(moving);
        assert_eq!(attack.await, Ok(true));
        assert_eq!(fight.borrow().attacked, [2.0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_move_ends_a_kill_between_its_attacks_right_away() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &frogzard,
            Fighter::fixed(Profile::generic()),
            Duration::from_millis(700),
            &[],
        );
        pin!(kill);
        assert!(timeout(TICK, &mut kill).await.is_err());
        let _moving = loader.moves().begin();
        assert_eq!(timeout(Duration::ZERO, &mut kill).await, Ok(Ok(false)));
        assert_eq!(fight.borrow().cast, [1]);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_combat_or_the_map_ends_a_kill() {
        for joining in [false, true] {
            let (loader, fight, events) = fighting(Fight {
                map: "battleon",
                cells: &["r2"],
                cell: "r2",
                monsters: sturdy_frogzard(),
                ..Fight::default()
            });
            let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
            let subscribe = |wants| events.subscribe(wants);
            let fought_and_left = timeout(Duration::from_secs(60), async {
                tokio::join!(
                    kill(
                        &loader,
                        subscribe,
                        &counter_attacks,
                        &frogzard,
                        Fighter::fixed(Profile::generic()),
                        TICK,
                        &[],
                    ),
                    async {
                        sleep(TICK * 2 + TICK / 2).await;
                        let begun = loader.total_calls();
                        let left = if joining {
                            player::join(&loader, &subscribe, "yulgar", None, None).await
                        } else {
                            exit(&loader).await
                        };
                        (begun, left)
                    },
                )
            });
            let (killed, (begun, left)) = fought_and_left.await.expect("the kill and the move end");
            assert_eq!(killed, Ok(false), "joining {joining}");
            assert_eq!(left, Ok(true), "joining {joining}");
            let fought: Vec<_> = loader.calls()[begun..]
                .iter()
                .copied()
                .filter(|call| call.starts_with("combat."))
                .collect();
            assert_eq!(
                fought,
                ["combat.cancelAutoAttack", "combat.cancelTarget"],
                "joining {joining}"
            );
            let map = if joining { "yulgar" } else { "battleon" };
            assert_eq!(fight.borrow().map, map);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_kill_asked_for_while_leaving_combat_waits_until_combat_is_left() {
        let (loader, _, events) = fighting(Fight {
            cells: &["r2"],
            cell: "r2",
            monsters: frogzards(),
            target: Some(2.0),
            ..Fight::default()
        });
        let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let ((left, ended), killed) = tokio::join!(
            async {
                let left = exit(&loader).await;
                (left, loader.total_calls())
            },
            async {
                sleep(TICK).await;
                kill(
                    &loader,
                    |wants| events.subscribe(wants),
                    &counter_attacks,
                    &frogzard,
                    Fighter::fixed(Profile::generic()),
                    TICK,
                    &[],
                )
                .await
            },
        );
        assert_eq!(left, Ok(true));
        assert_eq!(killed, Ok(true));
        let attacked = loader
            .calls()
            .iter()
            .position(|call| *call == "combat.engageMonster");
        assert!(attacked.is_some_and(|attacked| attacked >= ended));
    }

    #[tokio::test(start_paused = true)]
    async fn jumping_to_another_cell_ends_a_hunt() {
        let (loader, _, events) = fighting(Fight {
            cell: "r2",
            monsters: frogzards(),
            ..Fight::default()
        });
        let dead = MonsterQuery::MonMapId { mon_map_id: 1.0 };
        let hunted_and_jumped = timeout(Duration::from_secs(60), async {
            tokio::join!(
                hunt(&loader, |wants| events.subscribe(wants), &dead, false),
                async {
                    sleep(Duration::from_secs(1)).await;
                    player::jump(&loader, "Enter", None, true).await
                },
            )
        });
        assert_eq!(hunted_and_jumped.await, Ok((Ok(None), Ok(true))));
    }

    #[tokio::test(start_paused = true)]
    async fn going_to_another_map_ends_a_hunt_before_it_leaves() {
        for joining in [true, false] {
            let (loader, _, events) = fighting(Fight {
                map: "battleon",
                cell: "r2",
                monsters: frogzards(),
                transfer_lock: 1,
                ..Fight::default()
            });
            let dead = MonsterQuery::MonMapId { mon_map_id: 1.0 };
            let subscribe = |wants| events.subscribe(wants);
            let hunted_and_arrived = timeout(Duration::from_secs(60), async {
                tokio::join!(
                    async {
                        let hunted = hunt(&loader, subscribe, &dead, false).await;
                        (hunted, loader.total_calls())
                    },
                    async {
                        sleep(Duration::from_secs(1)).await;
                        if joining {
                            player::join(&loader, &subscribe, "yulgar", None, None).await
                        } else {
                            player::go_to(&loader, &subscribe, "Ally")
                                .await
                                .map(|arrival| arrival == player::Arrival::Arrived)
                        }
                    },
                )
            });
            let ((hunted, ended), arrived) = hunted_and_arrived.await.expect("the hunt ends");
            assert_eq!(hunted, Ok(None), "joining {joining}");
            assert_eq!(arrived, Ok(true), "joining {joining}");
            let left = loader
                .calls()
                .iter()
                .position(|call| matches!(*call, "player.joinMap" | "player.goToPlayer"));
            assert!(
                left.is_some_and(|left| ended <= left),
                "joining {joining}: {:?}",
                loader.calls()
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn farming_across_the_map_keeps_going_after_its_own_jump() {
        let (loader, fight, events) = fighting(Fight {
            cell: "Enter",
            monsters: frogzard_pack(),
            dropped_by: vec![1.0],
            temp: true,
            ..Fight::default()
        });
        assert_eq!(
            farm_teeth(&loader, &events, 1, ROAM).await,
            Ok(Farmed::Held)
        );
        assert_eq!(fight.borrow().cell, "r2");
        assert_eq!(loader.count("player.jump"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn farming_waits_out_a_move_made_by_another_task() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: vec![Monster {
                id: 2.0,
                name: "Frogzard",
                hp: 3,
            }],
            dropped_by: vec![2.0],
            temp: true,
            ..Fight::default()
        });
        let farming = farm_teeth(&loader, &events, 1, TargetSearch::Cell);
        pin!(farming);
        assert!(timeout(TICK / 2, &mut farming).await.is_err());
        assert_eq!(fight.borrow().cast, [1]);

        let moving = loader.moves().begin();
        fight.borrow_mut().target = None;
        let begun = loader.total_calls();
        assert!(timeout(Duration::from_secs(5), &mut farming).await.is_err());
        assert_eq!(loader.total_calls(), begun);

        drop(moving);
        assert_eq!(farming.await, Ok(Farmed::Held));
        assert_eq!(fight.borrow().monsters[0].hp, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn farming_in_one_cell_asked_for_during_a_move_stays_where_the_move_lands() {
        let (loader, fight, events) = fighting(Fight {
            cell: "Enter",
            monsters: frogzard_pack(),
            dropped_by: vec![1.0, 2.0],
            temp: true,
            ..Fight::default()
        });
        let moving = loader.moves().begin();
        let farming = farm_teeth(&loader, &events, 2, TargetSearch::Cell);
        pin!(farming);
        assert!(timeout(Duration::from_secs(5), &mut farming).await.is_err());
        fight.borrow_mut().cell = "r2";
        drop(moving);
        assert_eq!(farming.await, Ok(Farmed::Held));
        assert_eq!(loader.count("player.jump"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_kill_tick_reads_once_and_casts_once() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: sturdy_frogzard(),
            ..Fight::default()
        });
        let (counter_attacks, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counter_attacks,
            &frogzard,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(TICK / 2, &mut kill).await.is_err());
        let before = loader.total_calls();
        assert!(timeout(TICK, &mut kill).await.is_err());
        let tick = &loader.calls()[before..];
        assert_eq!(fight.borrow().cast, [1, 2]);
        assert_eq!(tick, ["combat.engageMonster", "combat.useSkill"]);
        assert_eq!(fight.borrow().snapshots, [(true, false, false); 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_overdue_tick_uses_the_latest_saved_profile() {
        use crate::domain::profiles::Library;
        use std::sync::Arc;

        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: sturdy_frogzard(),
            ..Fight::default()
        });
        let profile = |skill| {
            let mut library = Library::default();
            library.put(None, "Solo".into(), Profile::from_skills(&[Skill(skill)]));
            Arc::new(library)
        };
        let (edits, library) = tokio::sync::watch::channel(profile(1));
        let (counters, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counters,
            &frogzard,
            Fighter::named("Solo".into(), library).unwrap(),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(TICK / 2, &mut kill).await.is_err());
        for skill in [2, 3, 4, 1] {
            // No one polls the fight while the caller waits for a drop.
            advance(TICK).await;
            edits.send_replace(profile(skill));
            assert!(timeout(TICK / 2, &mut kill).await.is_err());
        }
        assert_eq!(fight.borrow().cast, [1, 2, 3, 4, 1]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_farm_tick_reads_once_and_casts_once() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: sturdy_frogzard(),
            max_stack: 10,
            ..Fight::default()
        });
        let farm = farm_teeth(&loader, &events, 1, TargetSearch::Cell);
        pin!(farm);
        assert!(timeout(TICK / 2, &mut farm).await.is_err());
        let before = loader.total_calls();
        assert!(timeout(TICK, &mut farm).await.is_err());
        let tick = &loader.calls()[before..];
        assert_eq!(fight.borrow().cast, [1, 2]);
        assert_eq!(tick, ["combat.engageMonster", "combat.useSkill"]);
        assert_eq!(fight.borrow().snapshots, [(true, false, false); 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_hold_keeps_the_target_and_resumes_without_advancing_the_rotation() {
        let (loader, fight, events) = fighting(Fight {
            cell: "r2",
            monsters: sturdy_frogzard(),
            ..Fight::default()
        });
        let (counters, frogzard) = (CounterAttacks::default(), named("Frogzard"));
        let kill = kill(
            &loader,
            |wants| events.subscribe(wants),
            &counters,
            &frogzard,
            Fighter::fixed(Profile::generic()),
            TICK,
            &[],
        );
        pin!(kill);
        assert!(timeout(TICK / 2, &mut kill).await.is_err());
        assert_eq!(events.subscribers(), 1);
        fight.borrow_mut().sun_heat = true;
        let before = loader.total_calls();
        assert!(timeout(TICK, &mut kill).await.is_err());
        assert_eq!(&loader.calls()[before..], ["combat.engageMonster"]);
        assert_eq!(fight.borrow().cast, [1]);

        counters.set_enabled(false);
        assert!(timeout(TICK, &mut kill).await.is_err());
        let fight = fight.borrow();
        assert_eq!(fight.snapshots.last(), Some(&(false, false, false)));
        assert_eq!(fight.attacked, [2.0]);
        assert_eq!(fight.cast, [1, 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_follow_move_ends_a_running_kill_and_the_next_kill_fights_where_it_led() {
        use tokio::sync::watch;

        use crate::{
            domain::{auth::Logins, follow::Follow},
            roster::{Place, Roster, Status},
        };

        let (loader, fight, events) = fighting(Fight {
            map: "battleon",
            cell: "r2",
            ally: "r2",
            monsters: sturdy_frogzard(),
            ..Fight::default()
        });
        let roster = Roster::default();
        let mut seat = roster.seat();
        seat.publish(Some(Status {
            username: "Follower".into(),
            place: Some(Place {
                server: "Twilly".into(),
                map: "battleon".into(),
                room: Some(1),
                house: None,
                cell: "r2".into(),
                pad: "Spawn".into(),
            }),
            script: None,
        }));
        let (viewer, logins) = (seat.viewer(), Logins::default());
        let (_stop, mut stop) = watch::channel(false);
        let subscribe = |wants| events.subscribe(wants);
        let mut follow = Follow::new("Ally", "Follower", subscribe);
        let following = follow.next(&loader, &subscribe, &viewer, &logins, &mut stop);
        pin!(following);
        let (counter_attacks, anything) = (CounterAttacks::default(), named("*"));
        let killing = || {
            kill(
                &loader,
                subscribe,
                &counter_attacks,
                &anything,
                Fighter::fixed(Profile::generic()),
                TICK,
                &[],
            )
        };

        let first = killing();
        pin!(first);
        tokio::select! {
            () = sleep(Duration::from_secs(2)) => {}
            killed = &mut first => panic!("the kill ended on its own: {killed:?}"),
            lost = &mut following => panic!("following stopped: {lost:?}"),
        }
        assert!(!fight.borrow().attacked.is_empty());

        fight.borrow_mut().ally = "Enter";
        events.publish(&json_packet(serde_json::json!({
            "cmd": "uotls", "unm": "Ally", "o": { "strFrame": "Enter", "strPad": "Spawn" }
        })));
        let begun = loader.total_calls();
        tokio::select! {
            killed = &mut first => assert_eq!(killed, Ok(false)),
            lost = &mut following => panic!("following stopped: {lost:?}"),
        }
        let calls = &loader.calls()[begun..];
        let jumped = calls
            .iter()
            .position(|call| *call == "player.jump")
            .unwrap();
        assert!(!attacks_or_casts(&calls[jumped..]), "{calls:?}");

        tokio::select! {
            () = sleep(Duration::from_secs(1)) => {}
            lost = &mut following => panic!("following stopped: {lost:?}"),
        }
        assert_eq!(fight.borrow().cell, "Enter");
        fight.borrow_mut().lair = "Enter";
        fight.borrow_mut().attacked.clear();
        tokio::select! {
            killed = killing() => assert_eq!(killed, Ok(true)),
            lost = &mut following => panic!("following stopped: {lost:?}"),
        }
        assert_eq!(fight.borrow().attacked.first(), Some(&2.0));
        assert_eq!(fight.borrow().cell, "Enter");
    }
}
