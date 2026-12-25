use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep_until};

use super::{
    arrive, has_avatar,
    inventory::{ItemCount, Row, item_count, list, reply, row, rows},
    wait_for_action, wait_until_ready,
};
use crate::bridge::{
    self, BridgeError, Event, Format, GameAction, Loader, Packet, Packets, Subscription, Value,
    packets::wire,
};

const LOAD_TIMEOUT: Duration = Duration::from_secs(10);
const BATCH: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Cadence {
    None,
    Daily,
    Weekly,
    Monthly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RewardKind {
    Guaranteed,
    Choice,
    Roll,
    Random,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuestReward {
    #[serde(flatten)]
    pub(super) item: ItemCount,
    max_stack: i32,
    pub(super) kind: RewardKind,
    pub(super) drop_chance: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct History {
    completed: bool,
    on_cooldown: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Quest {
    pub(super) id: i32,
    pub(super) name: String,
    pub(super) status: QuestStatus,
    pub(super) cadence: Cadence,
    pub(super) once: bool,
    slot: Option<i32>,
    value: Option<i32>,
    pub(super) requirements: Vec<ItemCount>,
    pub(super) rewards: Vec<QuestReward>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum QuestStatus {
    Available,
    InProgress,
    Done,
    WaitingForReset,
    Locked,
}

fn reward_from(value: Value) -> Option<QuestReward> {
    let row = row(value)?;
    Some(QuestReward {
        item: item_count(&row)?,
        max_stack: row.integer("maxStack").unwrap_or(1),
        kind: match row.text("kind").as_str() {
            "choice" => RewardKind::Choice,
            "roll" => RewardKind::Roll,
            "random" => RewardKind::Random,
            _ => RewardKind::Guaranteed,
        },
        drop_chance: row.number("dropChance").unwrap_or(100.0),
    })
}

fn quest_from(value: Value) -> Option<Quest> {
    let Value::Object(mut fields) = value else {
        return None;
    };
    let requirements = list(&mut fields, "requirements")
        .into_iter()
        .filter_map(|value| item_count(&row(value)?))
        .collect();
    let rewards = list(&mut fields, "rewards")
        .into_iter()
        .filter_map(reward_from)
        .collect();
    let quest = Row(fields);
    Some(Quest {
        id: quest.positive("id")?,
        name: quest.text("name"),
        status: match quest.text("status").as_str() {
            "available" => QuestStatus::Available,
            "inProgress" => QuestStatus::InProgress,
            "done" => QuestStatus::Done,
            "waitingForReset" => QuestStatus::WaitingForReset,
            _ => QuestStatus::Locked,
        },
        cadence: match quest.text("cadence").as_str() {
            "daily" => Cadence::Daily,
            "weekly" => Cadence::Weekly,
            "monthly" => Cadence::Monthly,
            _ => Cadence::None,
        },
        once: quest.flag("once"),
        slot: quest.integer("slot"),
        value: quest.integer("value"),
        requirements,
        rewards,
    })
}

pub(crate) async fn get(
    loader: &impl Loader,
    quest_id: i32,
    silent: bool,
) -> Result<Option<Quest>, BridgeError> {
    read_or_load(loader, quest_id, silent, || {
        Ok(quest_from(bridge::quests::get(loader, quest_id)?))
    })
    .await
}

pub(crate) fn drop_names(
    loader: &impl Loader,
    quest_ids: &[i32],
    include_rewards: bool,
    include_requirements: bool,
) -> Result<Vec<String>, BridgeError> {
    let names = bridge::quests::get_drop_names(
        loader,
        id_list(quest_ids),
        include_rewards,
        include_requirements,
    )?;
    Ok(rows(names, |value| match value {
        Value::String(name) => Some(name),
        _ => None,
    }))
}

pub(crate) fn accepted(loader: &impl Loader) -> Result<Vec<Quest>, BridgeError> {
    Ok(rows(bridge::quests::get_accepted(loader)?, quest_from))
}

pub(crate) fn loaded_quests(loader: &impl Loader) -> Result<Vec<Quest>, BridgeError> {
    Ok(rows(bridge::quests::get_loaded(loader)?, quest_from))
}

pub(crate) async fn fake_complete(
    loader: &impl Loader,
    quest_id: i32,
    silent: bool,
) -> Result<bool, BridgeError> {
    if !load(loader, quest_id, silent).await? {
        return Ok(false);
    }
    bridge::quests::fake_complete(loader, quest_id)
}

pub(crate) async fn history(
    loader: &impl Loader,
    quest_id: i32,
    silent: bool,
) -> Result<Option<History>, BridgeError> {
    read_or_load(loader, quest_id, silent, || {
        let history = row(bridge::quests::get_history(loader, quest_id)?);
        Ok(history.map(|history| History {
            completed: history.flag("completed"),
            on_cooldown: history.flag("onCooldown"),
        }))
    })
    .await
}

async fn read_or_load<T>(
    loader: &impl Loader,
    quest_id: i32,
    silent: bool,
    read: impl Fn() -> Result<Option<T>, BridgeError>,
) -> Result<Option<T>, BridgeError> {
    if quest_id <= 0 {
        return Ok(None);
    }
    if has_avatar(loader)?
        && let Some(value) = read()?
    {
        return Ok(Some(value));
    }
    if !load(loader, quest_id, silent).await? {
        return Ok(None);
    }
    read()
}

fn id_list(quest_ids: &[i32]) -> Value {
    Value::List(
        quest_ids
            .iter()
            .map(|&id| Value::Number(f64::from(id)))
            .collect(),
    )
}

pub(crate) enum QuestAction {
    Load,
    Accept,
    Complete { needs_choice: bool },
}

pub(crate) fn eligibility(
    loader: &impl Loader,
    quest_ids: &[i32],
) -> Result<Vec<(i32, QuestAction)>, BridgeError> {
    if !super::ready(loader)? {
        return Ok(Vec::new());
    }
    let actions = bridge::quests::get_eligibility(loader, id_list(quest_ids))?;
    Ok(rows(actions, |value| {
        let row = row(value)?;
        let action = match row.text("action").as_str() {
            "load" => QuestAction::Load,
            "accept" => QuestAction::Accept,
            "complete" => QuestAction::Complete {
                needs_choice: row.flag("needsChoice"),
            },
            _ => return None,
        };
        Some((row.positive("id")?, action))
    }))
}

pub(crate) fn presence(loader: &impl Loader, quest_ids: &[i32]) -> Result<Vec<bool>, BridgeError> {
    let flags = bridge::quests::get_presence(loader, id_list(quest_ids))?;
    let mut present = rows(flags, |flag| Some(flag == Value::Bool(true)));
    present.resize(quest_ids.len(), false);
    Ok(present)
}

fn all_loaded(loader: &impl Loader, quest_ids: &[i32]) -> Result<bool, BridgeError> {
    Ok(presence(loader, quest_ids)?
        .into_iter()
        .all(|present| present))
}

pub(crate) async fn load_batch(
    loader: &impl Loader,
    quest_ids: &[i32],
    silent: bool,
) -> Result<Vec<bool>, BridgeError> {
    if quest_ids.iter().all(|&id| id > 0) {
        return load_valid_batch(loader, quest_ids, silent).await;
    }
    let valid: Vec<_> = quest_ids.iter().copied().filter(|&id| id > 0).collect();
    let mut loaded = load_valid_batch(loader, &valid, silent).await?.into_iter();
    Ok(quest_ids
        .iter()
        .map(|&id| id > 0 && loaded.next().unwrap_or(false))
        .collect())
}

async fn load_valid_batch(
    loader: &impl Loader,
    quest_ids: &[i32],
    silent: bool,
) -> Result<Vec<bool>, BridgeError> {
    if quest_ids.is_empty() || !wait_until_ready(loader).await? {
        return Ok(vec![false; quest_ids.len()]);
    }
    let present = presence(loader, quest_ids)?;
    let mut missing = Vec::new();
    for (&quest_id, &present) in quest_ids.iter().zip(&present) {
        if !present && !missing.contains(&quest_id) {
            missing.push(quest_id);
        }
    }
    if missing.is_empty() {
        return Ok(present);
    }
    for batch in missing.chunks(BATCH) {
        let list = load_list(batch);
        let sent = arrive(loader, LOAD_TIMEOUT, |state| {
            if state != super::Readiness::Ready {
                return Ok(Some(false));
            }
            if all_loaded(loader, batch)? {
                return Ok(Some(true));
            }
            Ok(
                match bridge::quests::load(loader, &list, silent)?.as_deref() {
                    Some("sent") => Some(true),
                    Some("wait") => None,
                    _ => Some(false),
                },
            )
        })
        .await?;
        let loaded = sent
            && arrive(loader, LOAD_TIMEOUT, |state| {
                if state != super::Readiness::Ready {
                    return Ok(Some(false));
                }
                Ok(all_loaded(loader, batch)?.then_some(true))
            })
            .await?;
        if !loaded && !super::ready(loader)? {
            return Ok(vec![false; quest_ids.len()]);
        }
    }
    presence(loader, quest_ids)
}

fn load_list(batch: &[i32]) -> String {
    batch
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Default)]
pub(crate) struct Requests {
    next: Option<Instant>,
    resume: Option<i32>,
}

impl Requests {
    // Automation listens for getQuests replies. Never wait for a missing ID before
    // acting on loaded quests, even when a whole batch goes unanswered.
    pub(crate) fn request(
        &mut self,
        loader: &impl Loader,
        missing: &[i32],
    ) -> Result<(), BridgeError> {
        if missing.is_empty() {
            *self = Self::default();
            return Ok(());
        }
        let now = Instant::now();
        if self.next.is_some_and(|at| now < at) {
            return Ok(());
        }
        let start = self
            .resume
            .and_then(|id| missing.iter().position(|&n| n == id))
            .unwrap_or(0);
        let rest = &missing[start..];
        let batch = &rest[..rest.len().min(BATCH)];
        self.resume = match bridge::quests::load(loader, &load_list(batch), true)?.as_deref() {
            Some("wait") => rest.first().copied(),
            Some("sent") => rest.get(BATCH).copied(),
            _ => None,
        };
        // The game spaces requests 1.5 s apart. Only schedule another wake for
        // unsent IDs. Leave unanswered IDs until a later registry check.
        let delay = if self.resume.is_some() {
            Duration::from_secs(2)
        } else {
            LOAD_TIMEOUT
        };
        self.next = Some(now + delay);
        Ok(())
    }

    pub(crate) async fn retry(&mut self) {
        if let Some(at) = self.next
            && self.resume.is_some()
        {
            sleep_until(at).await;
            self.next = None;
        } else {
            std::future::pending().await
        }
    }
}

async fn load(loader: &impl Loader, quest_id: i32, silent: bool) -> Result<bool, BridgeError> {
    Ok(load_batch(loader, &[quest_id], silent).await?[0])
}

#[derive(Deserialize)]
pub(crate) struct AcceptQuestPacket {
    #[serde(rename = "QuestID", default, deserialize_with = "wire::integer")]
    quest_id: Option<i32>,
    #[serde(rename = "bSuccess", default, deserialize_with = "wire::flag")]
    success: bool,
}

impl Packet for AcceptQuestPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "acceptQuest";
}

#[derive(Deserialize)]
pub(crate) struct CompleteQuestPacket {
    #[serde(rename = "QuestID", default, deserialize_with = "wire::integer")]
    pub(crate) quest_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "wire::text")]
    pub(crate) name: String,
    #[serde(rename = "bSuccess", default, deserialize_with = "wire::flag")]
    pub(crate) success: bool,
}

impl Packet for CompleteQuestPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "ccqr";
}

pub(crate) async fn accept(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    quest_id: i32,
    silent: bool,
) -> Result<bool, BridgeError> {
    if !load(loader, quest_id, silent).await? {
        return Ok(false);
    }
    if bridge::quests::is_in_progress(loader, quest_id)? {
        return Ok(true);
    }
    if !wait_for_action(loader, GameAction::AcceptQuest).await? {
        return Ok(false);
    }
    let replies = Packets::<AcceptQuestPacket>::subscribe(subscribe);
    if !bridge::quests::accept(loader, quest_id)? {
        return bridge::quests::is_in_progress(loader, quest_id);
    }
    Ok(reply(&replies, |packet| {
        (packet.quest_id == Some(quest_id)).then_some(packet.success)
    })
    .await)
}

pub(crate) async fn accept_batch(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    quest_ids: &[i32],
    silent: bool,
) -> Result<Vec<bool>, BridgeError> {
    let loaded = load_batch(loader, quest_ids, silent).await?;
    let mut accepted = Vec::with_capacity(quest_ids.len());
    for (&quest_id, loaded) in quest_ids.iter().zip(loaded) {
        accepted.push(loaded && accept(loader, &subscribe, quest_id, silent).await?);
    }
    Ok(accepted)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "i32")]
pub(crate) enum TurnIns {
    Exact(i32),
    #[default]
    Maximum,
}

impl From<i32> for TurnIns {
    fn from(count: i32) -> Self {
        Self::Exact(count)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Completion {
    Succeeded,
    Failed,
    Ineligible,
}

pub(crate) async fn complete(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    quest_id: i32,
    turn_ins: TurnIns,
    reward_item_id: Option<i32>,
) -> Result<Completion, BridgeError> {
    if !wait_until_ready(loader).await?
        || !wait_for_action(loader, GameAction::TryQuestComplete).await?
    {
        return Ok(Completion::Failed);
    }
    let replies = Packets::<CompleteQuestPacket>::subscribe(subscribe);
    let reward = reward_item_id.unwrap_or(-1);
    let sent = match turn_ins {
        TurnIns::Exact(count) => bridge::quests::complete(loader, quest_id, count, reward)?,
        TurnIns::Maximum => {
            match bridge::quests::complete_max(loader, quest_id, reward)?.as_deref() {
                Some("ineligible") => return Ok(Completion::Ineligible),
                Some("sent") => true,
                _ => false,
            }
        }
    };
    if !sent {
        return Ok(Completion::Failed);
    }
    let success = reply(&replies, |packet| {
        (packet.quest_id == Some(quest_id)).then_some(packet.success)
    })
    .await;
    Ok(if success {
        Completion::Succeeded
    } else {
        Completion::Failed
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::Events,
        domain::testing::{FakeLoader, readiness},
    };

    fn object(fields: &[(&str, Value)]) -> Value {
        Value::Object(
            fields
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    fn text(value: &str) -> Value {
        Value::String(value.into())
    }

    fn quest_row(id: i32) -> Value {
        object(&[
            ("id", Value::Number(f64::from(id))),
            ("name", text("Quest")),
            ("status", text("available")),
        ])
    }

    fn packet(data: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        }
    }

    const DONE_BEFORE: i32 = 7;

    struct Log {
        loaded: Vec<i32>,
        in_progress: Vec<i32>,
        replies: Vec<serde_json::Value>,
        sent: Vec<(&'static str, Vec<Value>)>,
        loads_sent_at: Vec<tokio::time::Instant>,
        blocked: bool,
    }

    fn quest_log(
        loaded: Vec<i32>,
        in_progress: Vec<i32>,
        replies: Vec<serde_json::Value>,
    ) -> (FakeLoader, Rc<Events>, Rc<RefCell<Log>>) {
        let events = Rc::new(Events::default());
        let log = Rc::new(RefCell::new(Log {
            loaded,
            in_progress,
            replies,
            sent: Vec::new(),
            loads_sent_at: Vec::new(),
            blocked: false,
        }));
        let (publisher, state) = (events.clone(), log.clone());
        let loader = FakeLoader::new(move |callback, args| {
            let mut log = state.borrow_mut();
            let id = match args.first() {
                Some(Value::Number(id)) => *id as i32,
                _ => 0,
            };
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.hasAvatar" | "world.isActionAvailable" => Value::Bool(true),
                "quests.getHistory" if log.loaded.contains(&id) => object(&[
                    ("completed", Value::Bool(id == DONE_BEFORE)),
                    ("onCooldown", Value::Bool(false)),
                ]),
                "quests.getHistory" => Value::Null,
                "quests.get" if log.loaded.contains(&id) => quest_row(id),
                "quests.get" => Value::Null,
                "quests.getPresence" => {
                    let [Value::List(ids)] = args else {
                        panic!("presence needs quest IDs: {args:?}");
                    };
                    Value::List(
                        ids.iter()
                            .map(|id| {
                                let Value::Number(id) = id else {
                                    panic!("quest ID must be a number: {id:?}");
                                };
                                Value::Bool(log.loaded.contains(&(*id as i32)))
                            })
                            .collect(),
                    )
                }
                "quests.isInProgress" => Value::Bool(log.in_progress.contains(&id)),
                "quests.load" if log.blocked => Value::String("blocked".into()),
                "quests.load"
                    if log
                        .loads_sent_at
                        .last()
                        .is_some_and(|sent| sent.elapsed() < Duration::from_millis(1500)) =>
                {
                    Value::String("wait".into())
                }
                "quests.load" | "quests.accept" | "quests.complete" => {
                    log.sent.push((callback, args.to_vec()));
                    if let Some(Value::String(list)) = args.first() {
                        let ids = list
                            .split(',')
                            .map(|id| id.parse::<i32>().unwrap())
                            .filter(|&id| id > 0);
                        log.loaded.extend(ids);
                        log.loads_sent_at.push(tokio::time::Instant::now());
                        return Ok(Value::String("sent".into()));
                    }
                    let upto = log
                        .replies
                        .iter()
                        .position(|reply| reply["QuestID"] == json!(id))
                        .map_or(log.replies.len(), |at| at + 1);
                    for reply in log.replies.drain(..upto) {
                        publisher.publish(&packet(reply));
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, events, log)
    }

    #[test]
    fn a_quest_lists_what_it_takes_and_each_reward_with_its_kind() {
        let quest = object(&[
            ("id", Value::Number(6552.0)),
            ("name", text("Power UP!")),
            ("cadence", text("daily")),
            ("status", text("waitingForReset")),
            ("once", Value::Bool(false)),
            ("slot", Value::Number(75.0)),
            ("value", Value::Number(8.0)),
            (
                "requirements",
                Value::List(vec![object(&[
                    ("itemId", Value::Number(45277.0)),
                    ("name", text("Arcane Energy")),
                    ("quantity", Value::Number(6.0)),
                ])]),
            ),
            (
                "rewards",
                Value::List(vec![
                    object(&[
                        ("itemId", Value::Number(45230.0)),
                        ("name", text("Shadowscythe Templar")),
                        ("quantity", Value::Number(1.0)),
                        ("maxStack", Value::Number(1.0)),
                        ("kind", text("choice")),
                        ("dropChance", Value::Number(100.0)),
                    ]),
                    object(&[
                        ("itemId", Value::Number(9.0)),
                        ("name", text("Gem")),
                        ("quantity", Value::Number(2.0)),
                        ("maxStack", Value::Number(300.0)),
                        ("kind", text("random")),
                        ("dropChance", Value::Number(25.0)),
                    ]),
                ]),
            ),
        ]);
        assert_eq!(
            serde_json::to_value(quest_from(quest).unwrap()).unwrap(),
            json!({ "id": 6552, "name": "Power UP!", "cadence": "daily", "once": false,
                    "status": "waitingForReset", "slot": 75, "value": 8,
                    "requirements": [{ "itemId": 45277, "name": "Arcane Energy", "quantity": 6 }],
                    "rewards": [
                        { "itemId": 45230, "name": "Shadowscythe Templar", "quantity": 1,
                          "maxStack": 1, "kind": "choice", "dropChance": 100.0 },
                        { "itemId": 9, "name": "Gem", "quantity": 2,
                          "maxStack": 300, "kind": "random", "dropChance": 25.0 }
                    ] })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn get_returns_cached_quests_even_when_the_quest_log_is_blocked() {
        let (loader, _, log) = quest_log(vec![7], Vec::new(), Vec::new());
        log.borrow_mut().blocked = true;
        let cached = get(&loader, 7, false).await.unwrap().unwrap();
        assert_eq!(cached.status, QuestStatus::Available);
        assert_eq!(loader.calls(), ["player.hasAvatar", "quests.get"]);
        assert_eq!(get(&loader, 9, false).await, Ok(None));
    }

    #[test]
    fn accepted_quests_include_their_current_status() {
        let loader = FakeLoader::new(|callback, _| {
            assert_eq!(callback, "quests.getAccepted");
            Ok(Value::List(vec![object(&[
                ("id", Value::Number(7.0)),
                ("status", text("inProgress")),
            ])]))
        });
        assert_eq!(
            accepted(&loader).unwrap()[0].status,
            QuestStatus::InProgress
        );
    }

    #[tokio::test(start_paused = true)]
    async fn history_reads_a_loaded_quest_in_two_game_calls_and_loads_a_missing_one() {
        let (loader, _, log) = quest_log(vec![DONE_BEFORE], Vec::new(), Vec::new());
        let done = history(&loader, DONE_BEFORE, false).await.unwrap().unwrap();
        assert_eq!((done.completed, done.on_cooldown), (true, false));
        assert_eq!(loader.total_calls(), 2);
        assert!(log.borrow().sent.is_empty());

        let fresh = history(&loader, 8, true).await.unwrap().unwrap();
        assert!(!fresh.completed);
        assert_eq!(
            log.borrow().sent,
            [(
                "quests.load",
                vec![Value::String("8".into()), Value::Bool(true)]
            )]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn loading_opens_the_quest_log_unless_asked_to_stay_silent() {
        let (loader, _, log) = quest_log(vec![7], Vec::new(), Vec::new());
        assert_eq!(load(&loader, 5, false).await, Ok(true));
        assert_eq!(load(&loader, 6, true).await, Ok(true));
        assert_eq!(load(&loader, 7, false).await, Ok(true));
        assert_eq!(
            log.borrow().sent,
            [
                (
                    "quests.load",
                    vec![Value::String("5".into()), Value::Bool(false)]
                ),
                (
                    "quests.load",
                    vec![Value::String("6".into()), Value::Bool(true)]
                ),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn quest_loads_close_together_each_wait_their_turn() {
        let (loader, _, log) = quest_log(Vec::new(), Vec::new(), Vec::new());
        for id in [8152, 8153, 8154] {
            assert_eq!(load(&loader, id, false).await, Ok(true), "quest {id}");
        }
        let sent = log.borrow().loads_sent_at.clone();
        assert_eq!(sent.len(), 3);
        assert!(
            sent.windows(2)
                .all(|pair| pair[1] - pair[0] >= Duration::from_millis(1500))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn disconnecting_during_a_load_stops_reads_of_the_quest_tree() {
        for reply in ["wait", "sent"] {
            let connected = std::cell::Cell::new(true);
            let loader = FakeLoader::new(move |callback, _| {
                Ok(match callback {
                    "player.getReadiness" => readiness(connected.get(), true, true),
                    "quests.getPresence" if connected.get() => {
                        Value::List(vec![Value::Bool(false)])
                    }
                    "quests.load" => {
                        connected.set(false);
                        Value::String(reply.into())
                    }
                    other => panic!("unexpected call {other}"),
                })
            });
            assert_eq!(load(&loader, 7, true).await, Ok(false));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_batch_does_not_block_the_next_request() {
        let (loader, _, log) = quest_log(Vec::new(), Vec::new(), Vec::new());
        let mut requests = Requests::default();
        let ids: Vec<_> = (1..=31).collect();
        requests.request(&loader, &ids).unwrap();
        requests.request(&loader, &ids).unwrap();
        assert_eq!(loader.total_calls(), 1);
        requests.retry().await;
        requests.request(&loader, &ids).unwrap();
        assert_eq!(log.borrow().sent[1].1[0], Value::String("31".into()));
        assert_eq!(loader.total_calls(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn nonpositive_quest_ids_fail_without_calling_the_game() {
        let (loader, _, _) = quest_log(Vec::new(), Vec::new(), Vec::new());
        assert_eq!(history(&loader, 0, true).await, Ok(None));
        assert_eq!(fake_complete(&loader, -1, true).await, Ok(false));
        assert_eq!(
            load_batch(&loader, &[0, -1], false).await,
            Ok(vec![false, false])
        );
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn nonpositive_quest_ids_do_not_delay_a_mixed_batch() {
        let (loader, _, log) = quest_log(vec![7], Vec::new(), Vec::new());
        let started = tokio::time::Instant::now();
        assert_eq!(
            load_batch(&loader, &[0, 5, -1, 7, 5], true).await,
            Ok(vec![false, true, false, true, true])
        );
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(loader.total_calls() <= 8);
        assert_eq!(
            log.borrow().sent,
            [("quests.load", vec![text("5"), Value::Bool(true)])]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_loads_only_missing_quests_thirty_to_a_request() {
        let wanted: Vec<i32> = (1..=35).chain([3, 40]).collect();
        let (loader, _, log) = quest_log(vec![40], Vec::new(), Vec::new());
        assert_eq!(load_batch(&loader, &wanted, true).await, Ok(vec![true; 37]));
        assert_eq!(loader.count("quests.get"), 0);
        let first: Vec<String> = (1..=30).map(|id| id.to_string()).collect();
        assert_eq!(
            log.borrow().sent,
            [
                (
                    "quests.load",
                    vec![Value::String(first.join(",")), Value::Bool(true)]
                ),
                (
                    "quests.load",
                    vec![Value::String("31,32,33,34,35".into()), Value::Bool(true)]
                ),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_accept_loads_together_then_accepts_each_in_turn() {
        let accepted = |id: u32, success: u8| json!({ "cmd": "acceptQuest", "QuestID": id, "bSuccess": success, "msg": "" });
        let (loader, events, log) = quest_log(
            Vec::new(),
            vec![8153],
            vec![accepted(8152, 1), accepted(8154, 0)],
        );
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            accept_batch(&loader, subscribe, &[8152, 8153, 8154], false).await,
            Ok(vec![true, true, false])
        );
        let sent: Vec<_> = log
            .borrow()
            .sent
            .iter()
            .map(|(call, args)| (*call, args[0].clone()))
            .collect();
        assert_eq!(
            sent,
            [
                ("quests.load", Value::String("8152,8153,8154".into())),
                ("quests.accept", Value::Number(8152.0)),
                ("quests.accept", Value::Number(8154.0)),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_blocked_quest_log_fails_without_waiting() {
        let (loader, _, log) = quest_log(vec![7], Vec::new(), Vec::new());
        log.borrow_mut().blocked = true;
        let started = tokio::time::Instant::now();
        assert_eq!(
            load_batch(&loader, &[7, 5, 5, 7], false).await,
            Ok(vec![true, false, false, true])
        );
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_accept_succeeds_only_if_the_quest_started_during_cooldown() {
        for accepted_during_cooldown in [true, false] {
            let started = tokio::time::Instant::now();
            let loader = FakeLoader::new(move |callback, args| {
                let cooled_down = !started.elapsed().is_zero();
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "quests.getPresence" => Value::List(vec![Value::Bool(true)]),
                    "quests.isInProgress" => {
                        assert_eq!(args, [Value::Number(6552.0)]);
                        Value::Bool(cooled_down && accepted_during_cooldown)
                    }
                    "world.isActionAvailable" => Value::Bool(cooled_down),
                    "quests.accept" => Value::Bool(false),
                    other => panic!("unexpected call {other} {args:?}"),
                })
            });
            let events = Events::default();
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                accept(&loader, subscribe, 6552, false).await,
                Ok(accepted_during_cooldown)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn accepting_finishes_on_the_servers_answer_for_that_quest() {
        let other = json!({ "cmd": "acceptQuest", "QuestID": 9, "bSuccess": 1, "msg": "success" });
        for (answer, expected) in [(1, true), (0, false)] {
            let ours =
                json!({ "cmd": "acceptQuest", "QuestID": 6552, "bSuccess": answer, "msg": "" });
            let (loader, events, _) = quest_log(Vec::new(), Vec::new(), vec![other.clone(), ours]);
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                accept(&loader, subscribe, 6552, false).await,
                Ok(expected),
                "bSuccess {answer}"
            );
            assert_eq!(loader.count("quests.isInProgress"), 1);
        }

        let (loader, events, log) = quest_log(vec![6552], vec![6552], Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(accept(&loader, subscribe, 6552, false).await, Ok(true));
        assert_eq!(loader.count("world.isActionAvailable"), 0);
        assert!(log.borrow().sent.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn completing_finishes_on_the_servers_answer_for_that_quest() {
        let done = |id: u32, success: u8| json!({ "cmd": "ccqr", "QuestID": id, "bSuccess": success, "sName": "Power UP!", "msg": "" });
        let (loader, events, log) =
            quest_log(vec![6552], vec![6552], vec![done(9, 1), done(6552, 1)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            complete(&loader, subscribe, 6552, TurnIns::Exact(1), Some(45230)).await,
            Ok(Completion::Succeeded)
        );
        assert_eq!(
            log.borrow().sent,
            [(
                "quests.complete",
                vec![
                    Value::Number(6552.0),
                    Value::Number(1.0),
                    Value::Number(45230.0)
                ]
            )]
        );

        let (loader, events, log) = quest_log(vec![6552], vec![6552], vec![done(6552, 0)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            complete(&loader, subscribe, 6552, TurnIns::Exact(2), None).await,
            Ok(Completion::Failed)
        );
        assert_eq!(
            log.borrow().sent[0].1,
            [
                Value::Number(6552.0),
                Value::Number(2.0),
                Value::Number(-1.0)
            ]
        );

        let (loader, events, _) = quest_log(vec![6552], vec![6552], vec![done(9, 1)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            complete(&loader, subscribe, 6552, TurnIns::Exact(1), None).await,
            Ok(Completion::Failed)
        );
    }
}
