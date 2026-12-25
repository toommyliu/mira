use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use crate::{
    bridge::{BridgeError, Event, Format, Loader, Packets, Subscription},
    domain::{
        drops::GetDropPacket,
        inventory::AddItemsPacket,
        quests::{self, Completion, QuestAction},
    },
};

const CHECK_EVERY: Duration = Duration::from_secs(5);
const BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Registered {
    pub(crate) quest_id: i32,
    pub(crate) reward_item_id: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuestConfig {
    pub(crate) enabled: bool,
    pub(crate) accept_rewards: bool,
    pub(crate) accept_requirements: bool,
}

impl Default for QuestConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            accept_rewards: false,
            accept_requirements: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct QuestRegistryState {
    pub(crate) quests: Vec<Registered>,
    pub(crate) config: QuestConfig,
}

impl QuestRegistryState {
    pub(crate) fn register(&mut self, quests: impl IntoIterator<Item = Registered>) {
        for quest in quests {
            if quest.quest_id <= 0 {
                continue;
            }
            let quest = Registered {
                reward_item_id: quest.reward_item_id.filter(|id| *id > 0),
                ..quest
            };
            match self
                .quests
                .iter_mut()
                .find(|registered| registered.quest_id == quest.quest_id)
            {
                Some(registered) => *registered = quest,
                None => self.quests.push(quest),
            }
        }
    }

    pub(crate) fn unregister(&mut self, quest_ids: &[i32]) {
        self.quests
            .retain(|registered| !quest_ids.contains(&registered.quest_id));
    }

    pub(super) fn quest_ids(&self) -> Vec<i32> {
        self.quests
            .iter()
            .map(|registered| registered.quest_id)
            .collect()
    }

    pub(super) fn accepts_drops(&self) -> bool {
        !self.quests.is_empty() && (self.config.accept_rewards || self.config.accept_requirements)
    }

    pub(super) fn drop_names(
        &self,
        loader: &impl Loader,
        ids: &[i32],
    ) -> Result<Vec<String>, BridgeError> {
        if !self.accepts_drops() {
            return Ok(Vec::new());
        }
        quests::drop_names(
            loader,
            ids,
            self.config.accept_rewards,
            self.config.accept_requirements,
        )
    }
}

#[derive(Default)]
struct Memory {
    loads: quests::Requests,
    warned: Vec<i32>,
    failures: HashMap<i32, (Instant, usize)>,
}

impl Memory {
    fn cooling(&self, quest_id: i32) -> bool {
        self.failures.get(&quest_id).is_some_and(|(at, strikes)| {
            Instant::now() < *at + BACKOFF[(strikes - 1).min(BACKOFF.len() - 1)]
        })
    }

    fn settled(&mut self, quest_id: i32, done: bool) {
        if done {
            self.failures.remove(&quest_id);
            return;
        }
        let strikes = self
            .failures
            .get(&quest_id)
            .map_or(0, |(_, strikes)| *strikes);
        self.failures
            .insert(quest_id, (Instant::now(), strikes + 1));
    }
}

pub(super) fn quests_loaded(event: &Event) -> bool {
    let Event::ExtensionResponse { packet } = event else {
        return false;
    };
    packet.matches(Format::Json, "getQuests") || packet.matches(Format::Json, "getQuests2")
}

fn quest_change(event: &Event) -> bool {
    quests_loaded(event)
        || Packets::<AddItemsPacket>::wants(event)
        || Packets::<GetDropPacket>::wants(event)
}

pub(crate) async fn run(
    loader: impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    mut state: watch::Receiver<QuestRegistryState>,
) {
    let mut memory = Memory::default();
    loop {
        let Ok(quest_ids) = state
            .wait_for(|current| current.config.enabled && !current.quests.is_empty())
            .await
            .map(|current| current.quest_ids())
        else {
            return;
        };
        memory.loads = quests::Requests::default();
        let changes = subscribe(quest_change);
        loop {
            if let Err(error) = settle(&loader, &subscribe, &state, &quest_ids, &mut memory).await {
                tracing::debug!(%error, "registered quests skipped a check");
            }
            tokio::select! {
                biased;
                changed = state.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    break;
                },
                _ = changes.next() => changes.clear(),
                () = memory.loads.retry() => {}
                () = sleep(CHECK_EVERY) => {}
            }
        }
    }
}

async fn settle(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    state: &watch::Receiver<QuestRegistryState>,
    quest_ids: &[i32],
    memory: &mut Memory,
) -> Result<(), BridgeError> {
    let mut actions = quests::eligibility(loader, quest_ids)?;
    let missing: Vec<_> = actions
        .iter()
        .filter_map(|(id, action)| matches!(action, QuestAction::Load).then_some(*id))
        .collect();
    memory.loads.request(loader, &missing)?;
    while advance(loader, subscribe, state, memory, actions).await? {
        if state.has_changed().unwrap_or(true) {
            break;
        }
        actions = quests::eligibility(loader, quest_ids)?;
    }
    Ok(())
}

fn still_registered(
    state: &watch::Receiver<QuestRegistryState>,
    quest_id: i32,
) -> Option<Registered> {
    let state = state.borrow();
    if !state.config.enabled {
        return None;
    }
    state
        .quests
        .iter()
        .find(|registered| registered.quest_id == quest_id)
        .copied()
}

async fn advance(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    state: &watch::Receiver<QuestRegistryState>,
    memory: &mut Memory,
    actions: Vec<(i32, QuestAction)>,
) -> Result<bool, BridgeError> {
    let mut acted = false;
    for (quest_id, action) in actions {
        let Some(Registered { reward_item_id, .. }) = still_registered(state, quest_id) else {
            continue;
        };
        if memory.cooling(quest_id) {
            continue;
        }
        let done = match action {
            QuestAction::Load => continue,
            QuestAction::Accept => {
                let accept = quests::accept(loader, subscribe, quest_id, true);
                unless_changed(state, accept).await?
            }
            QuestAction::Complete { needs_choice } => {
                if reward_item_id.is_none() && needs_choice {
                    if !memory.warned.contains(&quest_id) {
                        memory.warned.push(quest_id);
                        tracing::warn!(
                            quest_id,
                            "a registered quest needs a reward pick to complete"
                        );
                    }
                    continue;
                }
                let complete = quests::complete(
                    loader,
                    subscribe,
                    quest_id,
                    quests::TurnIns::Maximum,
                    reward_item_id,
                );
                match unless_changed(state, complete).await? {
                    Some(Completion::Ineligible) => continue,
                    result => result.map(|completion| completion == Completion::Succeeded),
                }
            }
        };
        let Some(done) = done else {
            return Ok(false);
        };
        memory.settled(quest_id, done);
        acted |= done;
    }
    Ok(acted)
}

async fn unless_changed<T>(
    state: &watch::Receiver<QuestRegistryState>,
    action: impl Future<Output = Result<T, BridgeError>>,
) -> Result<Option<T>, BridgeError> {
    let mut changes = state.clone();
    tokio::select! {
        biased;
        _ = changes.changed() => Ok(None),
        done = action => done.map(Some),
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;
    use tokio::task::LocalSet;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness, value},
    };

    #[derive(Default)]
    struct Log {
        in_progress: bool,
        has_items: bool,
        choice: bool,
        unregister_on_complete: bool,
        refuse_complete: bool,
        action_blocked: bool,
        calls: usize,
        checks: u32,
        checked_ids: Vec<Value>,
        loading_avatar: bool,
        missing: bool,
        defer_load: bool,
        loads: u32,
        accepted: u32,
        completed: Vec<f64>,
    }

    fn packet(data: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        }
    }

    fn start(
        log: Log,
    ) -> (
        Rc<RefCell<Log>>,
        Rc<Events>,
        Rc<watch::Sender<QuestRegistryState>>,
    ) {
        let log = Rc::new(RefCell::new(log));
        let events = Rc::new(Events::default());
        let (settings, receiver) = watch::channel(QuestRegistryState::default());
        let settings = Rc::new(settings);
        let (state, publisher, script) = (log.clone(), events.clone(), settings.clone());
        let loader = FakeLoader::new(move |callback, args| {
            let mut log = state.borrow_mut();
            log.calls += 1;
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, !log.loading_avatar),
                "world.isActionAvailable" => Value::Bool(!log.action_blocked),
                "quests.getEligibility" => {
                    let [Value::List(ids)] = args else {
                        panic!("eligibility needs quest IDs: {args:?}");
                    };
                    log.checked_ids.clone_from(ids);
                    log.checks += 1;
                    let mut actions = Vec::new();
                    if log.missing {
                        actions.push(value(json!({ "id": 7, "action": "load" })));
                    } else if !log.in_progress {
                        actions.push(value(json!({ "id": 7, "action": "accept" })));
                    } else if log.has_items {
                        actions.push(value(
                            json!({ "id": 7, "action": "complete", "needsChoice": log.choice }),
                        ));
                    }
                    if ids.contains(&Value::Number(999_999.0)) {
                        actions.push(value(json!({"id": 999_999, "action": "load"})));
                    }
                    Value::List(actions)
                }
                "quests.getPresence" => Value::List(vec![Value::Bool(!log.missing)]),
                "quests.load" => {
                    log.loads += 1;
                    if args[0] == Value::String("999999".into()) {
                        return Ok(Value::String("sent".into()));
                    }
                    assert_eq!(args, [Value::String("7".into()), Value::Bool(true)]);
                    if log.defer_load {
                        return Ok(Value::String("wait".into()));
                    }
                    log.missing = false;
                    publisher.publish(&packet(json!({ "cmd": "getQuests" })));
                    Value::String("sent".into())
                }
                "quests.isInProgress" => Value::Bool(log.in_progress),
                "quests.accept" => {
                    log.in_progress = true;
                    log.accepted += 1;
                    publisher.publish(&packet(
                        json!({ "cmd": "acceptQuest", "QuestID": 7, "bSuccess": 1 }),
                    ));
                    Value::Bool(true)
                }
                "quests.completeMax" => {
                    let [_, Value::Number(reward)] = args else {
                        panic!("completeMax needs a quest and a reward: {args:?}");
                    };
                    log.completed.push(*reward);
                    if log.refuse_complete {
                        publisher.publish(&packet(
                            json!({ "cmd": "ccqr", "QuestID": 7, "bSuccess": 0 }),
                        ));
                        return Ok(Value::String("sent".into()));
                    }
                    log.in_progress = false;
                    log.has_items = false;
                    if log.unregister_on_complete {
                        script.send_modify(|state| state.unregister(&[7]));
                    }
                    publisher.publish(&packet(
                        json!({ "cmd": "ccqr", "QuestID": 7, "bSuccess": 1 }),
                    ));
                    Value::String("sent".into())
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        let subscriber = events.clone();
        tokio::task::spawn_local(run(
            loader,
            move |wants| subscriber.subscribe(wants),
            receiver,
        ));
        (log, events, settings)
    }

    fn gain_items(events: &Events) {
        events.publish(&packet(json!({ "cmd": "addItems", "items": {} })));
    }

    async fn settle() {
        sleep(Duration::from_millis(50)).await;
    }

    fn register(state: &watch::Sender<QuestRegistryState>, reward_item_id: Option<i32>) {
        state.send_modify(|state| {
            state.register([Registered {
                quest_id: 7,
                reward_item_id,
            }])
        });
    }

    #[tokio::test(start_paused = true)]
    async fn an_unrelated_item_gain_checks_all_registered_quests_in_constant_calls() {
        for count in [1, 10, 30] {
            LocalSet::new()
                .run_until(async {
                    let (log, events, state) = start(Log {
                        in_progress: true,
                        ..Log::default()
                    });
                    state.send_modify(|state| {
                        state.register((1..=count).map(|quest_id| Registered {
                            quest_id,
                            reward_item_id: None,
                        }))
                    });
                    settle().await;
                    let before = log.borrow().calls;
                    gain_items(&events);
                    settle().await;
                    let log = log.borrow();
                    assert_eq!(log.calls - before, 2);
                    assert_eq!(log.checks, 2);
                    assert_eq!(
                        log.checked_ids,
                        (1..=count)
                            .map(|id| Value::Number(f64::from(id)))
                            .collect::<Vec<_>>()
                    );
                })
                .await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn missing_quests_load_once_the_avatar_is_ready_and_are_checked_again() {
        LocalSet::new()
            .run_until(async {
                let (log, events, state) = start(Log {
                    loading_avatar: true,
                    missing: true,
                    ..Log::default()
                });
                register(&state, None);
                settle().await;
                assert_eq!(log.borrow().calls, 1);
                log.borrow_mut().loading_avatar = false;
                gain_items(&events);
                settle().await;
                assert_eq!(log.borrow().loads, 1);
                assert_eq!(log.borrow().accepted, 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn disabling_quests_stops_load_retries_and_item_subscriptions() {
        LocalSet::new()
            .run_until(async {
                let (log, events, state) = start(Log {
                    missing: true,
                    defer_load: true,
                    ..Log::default()
                });
                register(&state, None);
                settle().await;
                assert_eq!(log.borrow().loads, 1);
                assert_eq!(events.subscribers(), 1);
                let before = log.borrow().calls;
                state.send_modify(|state| state.config.enabled = false);
                settle().await;
                assert_eq!(events.subscribers(), 0);
                gain_items(&events);
                sleep(CHECK_EVERY * 2).await;
                assert_eq!(log.borrow().calls, before);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_quest_is_accepted_then_completed_with_every_turn_in_once_its_items_arrive() {
        LocalSet::new()
            .run_until(async {
                let (log, events, state) = start(Log::default());
                register(&state, None);
                settle().await;
                assert_eq!(log.borrow().accepted, 1);
                assert!(log.borrow().completed.is_empty());

                log.borrow_mut().has_items = true;
                gain_items(&events);
                settle().await;
                let log = log.borrow();
                assert_eq!(log.completed, [-1.0]);
                assert_eq!(log.accepted, 2, "the repeatable quest is accepted again");
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn items_gained_in_a_burst_are_checked_once() {
        LocalSet::new()
            .run_until(async {
                let (log, events, state) = start(Log {
                    in_progress: true,
                    ..Log::default()
                });
                register(&state, None);
                settle().await;
                let before = log.borrow().checks;
                for _ in 0..5 {
                    gain_items(&events);
                }
                settle().await;
                assert_eq!(log.borrow().checks - before, 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_choice_quest_completes_only_with_a_reward_pick() {
        LocalSet::new()
            .run_until(async {
                let (log, _events, state) = start(Log {
                    in_progress: true,
                    has_items: true,
                    choice: true,
                    ..Log::default()
                });
                register(&state, None);
                sleep(CHECK_EVERY * 2).await;
                assert!(log.borrow().completed.is_empty());

                register(&state, Some(50));
                settle().await;
                assert_eq!(log.borrow().completed, [50.0]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_quest_unregistered_mid_check_is_not_accepted_again() {
        LocalSet::new()
            .run_until(async {
                let (log, _events, state) = start(Log {
                    in_progress: true,
                    has_items: true,
                    unregister_on_complete: true,
                    ..Log::default()
                });
                register(&state, None);
                sleep(CHECK_EVERY * 2).await;
                let log = log.borrow();
                assert_eq!(log.completed.len(), 1);
                assert_eq!(log.accepted, 0);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn paused_or_unregistered_quests_are_left_alone() {
        LocalSet::new()
            .run_until(async {
                let (log, _events, state) = start(Log::default());
                state.send_modify(|state| state.config.enabled = false);
                register(&state, None);
                sleep(CHECK_EVERY * 2).await;
                assert_eq!(log.borrow().accepted, 0);

                state.send_modify(|state| {
                    state.config.enabled = true;
                    state.unregister(&[7]);
                });
                sleep(CHECK_EVERY * 2).await;
                assert_eq!(log.borrow().accepted, 0);

                {
                    let mut log = log.borrow_mut();
                    log.in_progress = true;
                    log.has_items = true;
                    log.action_blocked = true;
                }
                register(&state, None);
                settle().await;
                state.send_modify(|state| state.unregister(&[7]));
                log.borrow_mut().action_blocked = false;
                sleep(CHECK_EVERY * 2).await;
                assert!(
                    log.borrow().completed.is_empty(),
                    "a turn-in waiting on the cooldown is dropped when its quest is unregistered"
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn quests_sharing_the_last_item_can_use_the_very_next_pickup() {
        let events = Rc::new(Events::default());
        let mut state = QuestRegistryState::default();
        let ids = [7, 8];
        state.register(ids.map(|quest_id| Registered {
            quest_id,
            reward_item_id: None,
        }));
        let (_sender, receiver) = watch::channel(state);
        let completed = Rc::new(RefCell::new(Vec::new()));
        let item = Rc::new(std::cell::Cell::new(true));
        let loader = FakeLoader::new({
            let completed = completed.clone();
            let item = item.clone();
            let events = events.clone();
            move |callback, args| {
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "world.isActionAvailable" => Value::Bool(true),
                    "quests.getEligibility" => Value::List(
                        [7, 8]
                            .into_iter()
                            .filter(|id| item.get() && !completed.borrow().contains(id))
                            .map(|id| value(json!({"id": id, "action": "complete"})))
                            .collect(),
                    ),
                    "quests.completeMax" => {
                        let [Value::Number(id), _] = args else {
                            panic!()
                        };
                        if !item.replace(false) {
                            return Ok(Value::String("ineligible".into()));
                        }
                        let id = *id as i32;
                        completed.borrow_mut().push(id);
                        events.publish(&packet(json!({"cmd":"ccqr","QuestID":id,"bSuccess":1})));
                        Value::String("sent".into())
                    }
                    other => panic!("unexpected call {other}"),
                })
            }
        });
        let mut memory = Memory::default();
        for expected in [vec![7], vec![7, 8]] {
            item.set(true);
            super::settle(
                &loader,
                &|wants| events.subscribe(wants),
                &receiver,
                &ids,
                &mut memory,
            )
            .await
            .unwrap();
            assert_eq!(*completed.borrow(), expected);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_ready_quest_turns_in_while_another_load_is_unanswered() {
        let (log, events, state) = start(Log {
            in_progress: true,
            ..Log::default()
        });
        register(&state, None);
        state.send_modify(|state| {
            state.register([Registered {
                quest_id: 999_999,
                reward_item_id: None,
            }])
        });
        settle().await;
        let before = log.borrow().calls;
        log.borrow_mut().has_items = true;
        gain_items(&events);
        settle().await;
        let log = log.borrow();
        assert_eq!(log.completed.len(), 1);
        assert_eq!(log.loads, 1);
        assert_eq!(log.calls - before, 14, "turn in and accept again");
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_turn_in_waits_before_trying_again() {
        LocalSet::new()
            .run_until(async {
                let (log, events, state) = start(Log {
                    in_progress: true,
                    has_items: true,
                    refuse_complete: true,
                    ..Log::default()
                });
                register(&state, None);
                settle().await;
                assert_eq!(log.borrow().completed.len(), 1);

                gain_items(&events);
                settle().await;
                assert_eq!(
                    log.borrow().completed.len(),
                    1,
                    "new items don't retry a refused turn-in right away"
                );

                sleep(CHECK_EVERY).await;
                assert_eq!(log.borrow().completed.len(), 2);

                log.borrow_mut().refuse_complete = false;
                sleep(Duration::from_secs(3)).await;
                gain_items(&events);
                settle().await;
                assert_eq!(log.borrow().completed.len(), 2, "the backoff grows");
                sleep(CHECK_EVERY).await;
                assert_eq!(log.borrow().completed.len(), 3);
            })
            .await;
    }
}
