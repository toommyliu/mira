use std::{
    cell::{Cell, RefCell},
    pin::pin,
    rc::Rc,
};

use serde::Serialize;
use tokio::sync::watch;

use super::{Active, quests, unregister_items};
use crate::{
    bridge::{
        BridgeError, Event, Format, Loader, Subscription,
        packets::{Sender, raw},
    },
    domain::{
        self,
        drops::{self, DropItemPacket, GetDropPacket},
        inventory::{Item, ItemQuery, ReceivedItem},
        same_name,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DropConfig {
    pub(crate) enabled: bool,
    pub(crate) accept_ac: bool,
    pub(crate) accept_ac_member_only: bool,
    pub(crate) accept_non_ac: bool,
    pub(crate) accept_non_ac_member_only: bool,
    pub(crate) reject_others: bool,
}

impl Default for DropConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            accept_ac: false,
            accept_ac_member_only: false,
            accept_non_ac: false,
            accept_non_ac_member_only: false,
            reject_others: false,
        }
    }
}

impl DropConfig {
    fn accepts(&self, item: &Item) -> bool {
        match (item.coins(), item.member()) {
            (true, false) => self.accept_ac,
            (true, true) => self.accept_ac_member_only,
            (false, false) => self.accept_non_ac,
            (false, true) => self.accept_non_ac_member_only,
        }
    }

    pub(crate) fn acts_on_unregistered(&self) -> bool {
        self.accept_ac
            || self.accept_ac_member_only
            || self.accept_non_ac
            || self.accept_non_ac_member_only
            || self.reject_others
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct DropRegistryState {
    pub(crate) items: Vec<ItemQuery>,
    pub(crate) sounds: Vec<ItemQuery>,
    pub(crate) held: Vec<i32>,
    pub(crate) config: DropConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Waiting {
    pub(crate) item_id: i32,
    pub(crate) name: String,
    pub(crate) quantity: i32,
}

impl DropRegistryState {
    pub(crate) fn unregister(&mut self, items: &[ItemQuery]) {
        unregister_items(&mut self.items, items);
        unregister_items(&mut self.sounds, items);
    }

    pub(crate) fn clear(&mut self) {
        let items = std::mem::take(&mut self.items);
        unregister_items(&mut self.sounds, &items);
    }

    pub(crate) fn rings(&self, query: &ItemQuery) -> bool {
        self.sounds.iter().any(|sound| sound.same(query))
    }

    pub(crate) fn set_sound(&mut self, query: &ItemQuery, on: bool) {
        unregister_items(&mut self.sounds, std::slice::from_ref(query));
        if on {
            self.sounds.push(query.clone());
        }
    }

    fn applies_rules(&self, quests: &quests::QuestRegistryState) -> bool {
        self.config.enabled
            && (!self.items.is_empty()
                || quests.accepts_drops()
                || self.config.acts_on_unregistered())
    }

    fn registered(&self, id: Option<i32>, name: &str, quest_items: &[String]) -> bool {
        self.items.iter().any(|query| query.picks(id, name))
            || quest_items.iter().any(|item| same_name(item, name))
    }

    fn needs_check(&self, packet: &DropItemPacket, cache: &DropCache) -> bool {
        self.config.enabled
            && (!cache.loaded
                || !self.held.is_empty()
                || self.config.acts_on_unregistered()
                || packet.items.is_empty()
                || packet.items.iter().any(|item| {
                    item.name.is_empty()
                        || (item.item_id.is_none()
                            && self
                                .items
                                .iter()
                                .any(|query| matches!(query, ItemQuery::ItemId { .. })))
                        || self.registered(item.item_id, &item.name, &cache.names)
                }))
    }

    fn rings_for(&self, dropped: &ReceivedItem, quest_items: &[String]) -> bool {
        self.sounds
            .iter()
            .any(|query| query.picks(dropped.item_id, &dropped.name))
            && self.registered(dropped.item_id, &dropped.name, quest_items)
    }
}

enum DropAction {
    Accept,
    Reject,
}

enum DropCheck {
    Done,
    RetryOnDrop,
    RefreshQuests,
}

#[derive(Default)]
struct DropCache {
    names: Vec<String>,
    loaded: bool,
    failed_pickup: Option<i32>,
}

impl DropCache {
    fn show(&mut self, names: Vec<String>, loaded: bool, report: &impl Fn(&[String])) {
        self.loaded = loaded;
        if self.names != names {
            self.names = names;
            report(&self.names);
        }
    }
}

struct DropSubscription<F> {
    subscribe: F,
    state: RefCell<watch::Receiver<DropRegistryState>>,
    quests: RefCell<watch::Receiver<quests::QuestRegistryState>>,
    events: RefCell<Option<Rc<Subscription>>>,
    reloads: RefCell<Option<Rc<Subscription>>>,
    invalidated: Cell<bool>,
}

fn active(events: &RefCell<Option<Rc<Subscription>>>) -> Active<Subscription> {
    let events = events.borrow();
    Active(events.as_ref().map(Rc::downgrade).unwrap_or_default())
}

fn drop_event(event: &Event) -> bool {
    let Event::ExtensionResponse { packet } = event else {
        return false;
    };
    packet.is::<DropItemPacket>()
        || packet
            .read::<GetDropPacket>()
            .is_some_and(|reply| !reply.success)
}

fn quest_change(event: &Event) -> bool {
    match event {
        Event::Connection { .. } => true,
        Event::ExtensionResponse { packet } => {
            packet.matches(Format::Json, "getQuests") || packet.matches(Format::Json, "getQuests2")
        }
        Event::SmartFoxDebug { .. } => raw(event).is_some_and(|packet| {
            packet.from == Sender::Client
                && (packet.text.starts_with("%xt%zm%getQuests%")
                    || packet.text.starts_with("%xt%zm%getQuests2%"))
        }),
        _ => false,
    }
}

impl<F: Fn(fn(&Event) -> bool) -> Subscription> DropSubscription<F> {
    fn take_invalidation(&self) -> bool {
        self.invalidated.replace(false)
            || self
                .reloads
                .borrow()
                .as_ref()
                .is_some_and(|events| events.try_drain().is_some())
    }

    fn refresh(&self) {
        let mut state = self.state.borrow_mut();
        let mut quests = self.quests.borrow_mut();
        if !state.has_changed().unwrap_or(false) && !quests.has_changed().unwrap_or(false) {
            return;
        }
        let state = state.borrow_and_update();
        let quests = quests.borrow_and_update();
        let mut events = self.events.borrow_mut();
        if state.applies_rules(&quests) || !state.sounds.is_empty() || !state.held.is_empty() {
            events.get_or_insert_with(|| Rc::new((self.subscribe)(drop_event)));
        } else if events.take().is_some() {
            self.invalidated.set(true);
        }
        let mut reloads = self.reloads.borrow_mut();
        if events.is_some() && quests.accepts_drops() {
            reloads.get_or_insert_with(|| Rc::new((self.subscribe)(quest_change)));
        } else {
            *reloads = None;
        }
    }
}

pub(crate) fn run(
    loader: impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    mut state: watch::Receiver<DropRegistryState>,
    mut quest_state: watch::Receiver<quests::QuestRegistryState>,
    ring: impl Fn(),
    release: impl Fn(&[i32]),
    report: impl Fn(&[String]),
) -> (impl Future<Output = ()>, impl Fn()) {
    let listener = Rc::new(DropSubscription {
        subscribe,
        state: RefCell::new(state.clone()),
        quests: RefCell::new(quest_state.clone()),
        events: RefCell::default(),
        reloads: RefCell::default(),
        invalidated: Cell::new(false),
    });
    listener.state.borrow_mut().mark_changed();
    let pending = Rc::downgrade(&listener);
    let before_dispatch = move || {
        if let Some(listener) = pending.upgrade() {
            listener.refresh();
        }
    };
    let task = async move {
        let mut cache = DropCache::default();
        loop {
            state.borrow_and_update();
            if quest_state.borrow_and_update().has_changed() {
                cache.loaded = false;
            }
            listener.refresh();
            if listener.take_invalidation() {
                cache.loaded = false;
            }
            let mut retry = match settle(
                &loader,
                &listener,
                &state,
                &quest_state,
                &release,
                &report,
                &mut cache,
            )
            .await
            {
                Ok(DropCheck::Done) => false,
                Ok(DropCheck::RetryOnDrop) => true,
                Ok(DropCheck::RefreshQuests) => {
                    cache.loaded = false;
                    continue;
                }
                Err(error) => {
                    tracing::debug!(%error, "drop rules skipped a check");
                    true
                }
            };
            let events = active(&listener.events);
            let reloads = active(&listener.reloads);
            loop {
                let event = tokio::select! {
                    biased;
                    change = reloads.next(Subscription::next) => {
                        cache.loaded = false;
                        if matches!(change, Ok(Event::Connection { .. } | Event::SmartFoxDebug { .. })) {
                            continue;
                        }
                        break;
                    }
                    changed = state.changed() => {
                        if changed.is_err() { return; }
                        break;
                    }
                    changed = quest_state.changed() => {
                        if changed.is_err() { return; }
                        cache.loaded = false;
                        break;
                    }
                    event = events.next(Subscription::next) => event,
                };
                let packet = match event {
                    Ok(Event::ExtensionResponse { packet }) => packet,
                    Ok(_) => continue,
                    Err(_) => {
                        cache.loaded = false;
                        break;
                    }
                };
                if packet.is::<GetDropPacket>() {
                    retry = true;
                    continue;
                }
                let Some(packet) = packet.read::<DropItemPacket>() else {
                    continue;
                };
                let (rings, again, check) = {
                    let state = state.borrow();
                    let rings = packet
                        .items
                        .iter()
                        .any(|item| state.rings_for(item, &cache.names));
                    let again: Vec<i32> = state
                        .held
                        .iter()
                        .copied()
                        .filter(|id| packet.items.iter().any(|item| item.item_id == Some(*id)))
                        .collect();
                    (rings, again, retry || state.needs_check(&packet, &cache))
                };
                if rings {
                    ring();
                }
                if !again.is_empty() {
                    release(&again);
                }
                if check {
                    break;
                }
            }
        }
    };
    (task, before_dispatch)
}

async fn settle(
    loader: &impl Loader,
    listener: &DropSubscription<impl Fn(fn(&Event) -> bool) -> Subscription>,
    live: &watch::Receiver<DropRegistryState>,
    live_quests: &watch::Receiver<quests::QuestRegistryState>,
    release: &impl Fn(&[i32]),
    report: &impl Fn(&[String]),
    cache: &mut DropCache,
) -> Result<DropCheck, BridgeError> {
    let failed_pickup = cache.failed_pickup.take();
    let rules_changed =
        || live.has_changed().unwrap_or(true) || live_quests.has_changed().unwrap_or(true);
    let state = live.borrow().clone();
    let config = state.config;
    let applies_rules = {
        let quests = live_quests.borrow();
        if !quests.accepts_drops() {
            cache.show(Vec::new(), true, report);
        }
        state.applies_rules(&quests)
    };
    if !applies_rules {
        return Ok(DropCheck::Done);
    }
    if !domain::has_avatar(loader)? {
        return Ok(DropCheck::RetryOnDrop);
    }
    if !cache.loaded {
        let quests = live_quests.borrow().clone();
        let (names, loaded) = quests.drop_names(loader).await?;
        if live_quests.has_changed().unwrap_or(true) {
            return Ok(DropCheck::Done);
        }
        if let Some(changes) = listener
            .reloads
            .borrow()
            .as_ref()
            .and_then(|events| events.try_drain())
            && (changes.lagged
                || changes
                    .events
                    .iter()
                    .any(|event| matches!(event, Event::Connection { .. })))
        {
            return Ok(DropCheck::RefreshQuests);
        }
        cache.show(distinct(names), loaded, report);
    }
    let waiting = drops::items(loader)?;
    let gone: Vec<i32> = state
        .held
        .iter()
        .copied()
        .filter(|id| !waiting.iter().any(|item| item.item_id() == *id))
        .collect();
    if !gone.is_empty() {
        release(&gone);
        return Ok(DropCheck::Done);
    }
    let mut result = DropCheck::Done;
    for item in waiting {
        if state.held.contains(&item.item_id()) {
            continue;
        }
        let action = if state.registered(Some(item.item_id()), item.name(), &cache.names)
            || config.accepts(&item)
        {
            DropAction::Accept
        } else if config.reject_others && cache.loaded {
            DropAction::Reject
        } else {
            continue;
        };
        if rules_changed() {
            return Ok(DropCheck::Done);
        }
        let query = ItemQuery::ItemId {
            item_id: item.item_id(),
        };
        let done = match action {
            DropAction::Accept => {
                if failed_pickup == Some(item.item_id()) {
                    result = DropCheck::RetryOnDrop;
                    continue;
                }
                let (mut changes, mut quest_changes) = (live.clone(), live_quests.clone());
                let awaiting_reply = Cell::new(false);
                let subscribe = |wants| {
                    awaiting_reply.set(true);
                    (listener.subscribe)(wants)
                };
                let mut pickup = pin!(drops::accept(loader, subscribe, &query));
                let accepted = loop {
                    let changed = tokio::select! {
                        biased;
                        changed = changes.changed() => changed,
                        changed = quest_changes.changed() => changed,
                        done = &mut pickup => break done?,
                    };
                    if changed.is_err() || !awaiting_reply.get() {
                        return Ok(DropCheck::Done);
                    }
                    // Pause the rule listeners without abandoning the receipt or resetting its deadline.
                    listener.refresh();
                };
                if !accepted && rules_changed() {
                    // Recheck other offers on the rule edit. Retry this one on the next drop.
                    cache.failed_pickup = Some(item.item_id());
                }
                accepted
            }
            DropAction::Reject => drops::reject(loader, &query)?,
        };
        if listener.take_invalidation() {
            return Ok(DropCheck::RefreshQuests);
        }
        if !done {
            result = DropCheck::RetryOnDrop;
            tracing::debug!(?query, "drop rules couldn't handle a drop");
        }
    }
    Ok(result)
}

fn distinct(names: Vec<String>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for name in names {
        if !distinct.iter().any(|known| same_name(known, &name)) {
            distinct.push(name);
        }
    }
    distinct
}

pub(crate) async fn newly_taken(
    loader: &impl Loader,
    drops: &DropRegistryState,
    before: &quests::QuestRegistryState,
    after: &quests::QuestRegistryState,
) -> Result<Vec<Waiting>, BridgeError> {
    if !drops.config.enabled || !domain::has_avatar(loader)? {
        return Ok(Vec::new());
    }
    let queries = |names: Vec<String>| -> Vec<ItemQuery> {
        names
            .into_iter()
            .map(|name| ItemQuery::Name(name.into()))
            .collect()
    };
    let before = queries(before.drop_names(loader).await?.0);
    let after = queries(after.drop_names(loader).await?.0);
    Ok(drops::items(loader)?
        .into_iter()
        .filter(|item| {
            let taken = |queries: &[ItemQuery]| {
                queries
                    .iter()
                    .any(|query| query.picks(Some(item.item_id()), item.name()))
            };
            taken(&after)
                && !taken(&before)
                && !taken(&drops.items)
                && !drops.config.accepts(item)
                && !drops.held.contains(&item.item_id())
        })
        .map(|item| Waiting {
            item_id: item.item_id(),
            name: item.name().to_owned(),
            quantity: item.quantity,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use mira_protocol::packet::inventory::REPLY_TIMEOUT;
    use serde_json::json;
    use tokio::time::sleep;

    use super::*;
    use crate::{
        automation::{quests::Registered, register_items},
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet, readiness},
    };

    #[derive(Clone, Copy)]
    struct Drop {
        id: f64,
        name: &'static str,
        coins: bool,
        member: bool,
    }

    const GEM: Drop = Drop {
        id: 1.0,
        name: "Gem",
        coins: false,
        member: false,
    };
    const CAPE: Drop = Drop {
        id: 2.0,
        name: "Cape",
        coins: true,
        member: false,
    };
    const ARMOR: Drop = Drop {
        id: 3.0,
        name: "Armor",
        coins: true,
        member: true,
    };
    const PRIZE: Drop = Drop {
        id: 4.0,
        name: "Prize",
        coins: false,
        member: false,
    };

    #[derive(Default)]
    struct List {
        quest_loaded: bool,
        refuse_load: bool,
        reward: Option<&'static str>,
        refuse_pickup: bool,
        delay_pickup: bool,
        register_on_accept: Option<&'static str>,
        rings: u32,
        loading: bool,
        waiting: Vec<Drop>,
        accepted: Vec<&'static str>,
        rejected: Vec<&'static str>,
        quest_items: Vec<String>,
    }

    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn row(drop: &Drop) -> Value {
        object(vec![
            ("itemId", Value::Number(drop.id)),
            ("name", Value::String(drop.name.into())),
            ("quantity", Value::Number(1.0)),
            ("coins", Value::Bool(drop.coins)),
            ("member", Value::Bool(drop.member)),
        ])
    }

    fn selected(list: &List, args: &[Value]) -> Option<usize> {
        let [Value::Object(selector)] = args else {
            panic!("the drop list needs a selector: {args:?}");
        };
        let Some(Value::Number(id)) = selector.get("itemId") else {
            panic!("drops are handled by id: {selector:?}");
        };
        list.waiting.iter().position(|drop| drop.id == *id)
    }

    struct Game {
        source: Rc<Events>,
        loader: Rc<FakeLoader>,
        before_dispatch: Box<dyn Fn()>,
    }

    impl Game {
        fn reply(&self, drop: &Drop, success: bool) {
            self.publish(&packet(json!({
                "cmd": "getDrop", "ItemID": drop.id, "bSuccess": i32::from(success)
            })));
        }

        fn publish(&self, event: &Event) {
            (self.before_dispatch)();
            self.source.publish(event);
        }
    }

    type Fixture = (
        Rc<RefCell<List>>,
        Game,
        Rc<watch::Sender<DropRegistryState>>,
        watch::Sender<quests::QuestRegistryState>,
    );

    fn fake(
        state: Rc<RefCell<List>>,
        script: Rc<watch::Sender<DropRegistryState>>,
        publisher: Rc<Events>,
    ) -> FakeLoader {
        FakeLoader::new(move |callback, args| {
            let mut list = state.borrow_mut();
            Ok(match callback {
                "player.hasAvatar" => Value::Bool(true),
                "player.getReadiness" => readiness(true, true, !list.loading),
                "drops.getItems" => Value::List(list.waiting.iter().map(row).collect()),
                "drops.accept" if list.refuse_pickup => Value::Number(0.0),
                "drops.accept" => match selected(&list, args) {
                    Some(index) if list.delay_pickup => Value::Number(list.waiting[index].id),
                    Some(index) => {
                        let drop = list.waiting.remove(index);
                        list.accepted.push(drop.name);
                        if let Some(name) = list.register_on_accept.take() {
                            register(&script, name);
                        }
                        publisher.publish(&packet(json!({
                            "cmd": "getDrop", "ItemID": drop.id, "bSuccess": 1
                        })));
                        Value::Number(drop.id)
                    }
                    None => Value::Number(0.0),
                },
                "drops.reject" => match selected(&list, args) {
                    Some(index) => {
                        let drop = list.waiting.remove(index);
                        list.rejected.push(drop.name);
                        Value::Bool(true)
                    }
                    None => Value::Bool(false),
                },
                "quests.getPresence" => Value::List(vec![Value::Bool(list.quest_loaded)]),
                "quests.getDropNames" if list.quest_loaded && args[1] == Value::Bool(true) => {
                    Value::List(vec![Value::String(
                        list.reward.unwrap_or(PRIZE.name).into(),
                    )])
                }
                "quests.getDropNames" => Value::List(Vec::new()),
                "quests.load" if list.refuse_load => Value::String("refused".into()),
                "quests.load" => {
                    list.quest_loaded = true;
                    Value::String("sent".into())
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        })
    }

    fn start(waiting: Vec<Drop>) -> Fixture {
        let list = Rc::new(RefCell::new(List {
            waiting,
            ..List::default()
        }));
        let (rules, receiver) = watch::channel(DropRegistryState::default());
        let rules = Rc::new(rules);
        let events = Rc::new(Events::default());
        let loader = Rc::new(fake(list.clone(), rules.clone(), events.clone()));
        let (quests, quest_receiver) = watch::channel(quests::QuestRegistryState::default());
        let subscriber = events.clone();
        let (rings, releasing, reporting) = (list.clone(), rules.clone(), list.clone());
        let (task, before_dispatch) = run(
            loader.clone(),
            move |wants| subscriber.subscribe(wants),
            receiver,
            quest_receiver,
            move || rings.borrow_mut().rings += 1,
            move |released: &[i32]| {
                releasing.send_modify(|state| state.held.retain(|id| !released.contains(id)));
            },
            move |names: &[String]| reporting.borrow_mut().quest_items = names.to_vec(),
        );
        tokio::task::spawn_local(task);
        let game = Game {
            source: events,
            loader,
            before_dispatch: Box::new(before_dispatch),
        };
        (list, game, rules, quests)
    }

    fn drop_item(events: &Game, drop: &Drop) {
        events.publish(&packet(json!({
            "cmd": "dropItem",
            "items": { drop.id.to_string(): { "ItemID": drop.id, "sName": drop.name, "iQty": 1 } }
        })));
    }

    async fn settle() {
        sleep(Duration::from_millis(50)).await;
    }

    fn register(rules: &watch::Sender<DropRegistryState>, name: &str) {
        rules.send_modify(|state| {
            register_items(&mut state.items, vec![ItemQuery::Name(name.into())])
        });
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn idle_rules_release_the_drop_subscription() {
        let (_list, events, rules, _quests) = start(vec![]);
        settle().await;
        assert_eq!(events.source.subscribers(), 0);
        register(&rules, "Gem");
        settle().await;
        assert_eq!(events.source.subscribers(), 1);
        rules.send_modify(DropRegistryState::clear);
        settle().await;
        assert_eq!(events.source.subscribers(), 0);
    }

    fn accept_rewards(quests: &watch::Sender<quests::QuestRegistryState>) {
        quests.send_modify(|state| {
            state.register([Registered {
                quest_id: 7,
                reward_item_id: None,
            }]);
            state.config.accept_rewards = true;
        });
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn quest_reloads_update_rewards_without_registry_edits() {
        let (list, events, _rules, quests) = start(vec![]);
        accept_rewards(&quests);
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        for (cmd, reward) in [("getQuests", GEM), ("getQuests2", CAPE)] {
            list.borrow_mut().reward = Some(reward.name);
            events.publish(&packet(json!({ "cmd": cmd })));
            settle().await;
            assert_eq!(list.borrow().quest_items, [reward.name]);
            list.borrow_mut().waiting.push(reward);
            drop_item(&events, &reward);
            settle().await;
        }
        assert_eq!(list.borrow().accepted, ["Gem", "Cape"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn reconnecting_between_polls_invalidates_paused_quest_rewards() {
        let (list, events, rules, quests) = start(vec![]);
        accept_rewards(&quests);
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        rules.send_modify(|state| state.config.enabled = false);
        events.publish(&Event::Connection {
            status: "OnConnection".into(),
        });
        assert_eq!(events.source.subscribers(), 0);
        list.borrow_mut().reward = Some(GEM.name);
        rules.send_modify(|state| state.config.enabled = true);
        list.borrow_mut().waiting.push(GEM);
        drop_item(&events, &GEM);
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Gem"]);
        assert_eq!(list.borrow().accepted, ["Gem"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_queued_reconnect_precedes_resuming_rules_with_sound_alerts() {
        let (list, events, rules, quests) = start(vec![]);
        accept_rewards(&quests);
        rules.send_modify(|state| {
            state.config.reject_others = true;
            state.set_sound(&ItemQuery::Name("Gem".into()), true);
        });
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        rules.send_modify(|state| state.config.enabled = false);
        events.publish(&Event::Connection {
            status: "OnConnection".into(),
        });
        list.borrow_mut().reward = Some(GEM.name);
        list.borrow_mut().waiting.push(GEM);
        rules.send_modify(|state| state.config.enabled = true);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);
        assert!(list.borrow().rejected.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_quest_reload_during_a_pickup_changes_the_next_action() {
        let (list, events, rules, quests) = start(vec![GEM, CAPE]);
        list.borrow_mut().delay_pickup = true;
        accept_rewards(&quests);
        register(&rules, "Gem");
        rules.send_modify(|state| state.config.reject_others = true);
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        list.borrow_mut().reward = Some(CAPE.name);
        events.publish(&packet(json!({ "cmd": "getQuests2" })));
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        list.borrow_mut().waiting.retain(|drop| drop.id != GEM.id);
        list.borrow_mut().delay_pickup = false;
        events.reply(&GEM, true);
        settle().await;
        assert!(list.borrow().rejected.is_empty());
        assert_eq!(list.borrow().accepted, ["Cape"]);
        assert_eq!(events.loader.count("drops.accept"), 2);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn outgoing_quest_requests_invalidate_rewards_before_the_reply() {
        let (list, events, rules, quests) = start(vec![]);
        accept_rewards(&quests);
        rules.send_modify(|state| state.config.reject_others = true);
        settle().await;
        for (prefix, cmd, reward) in [
            ("[Sending - STR]", "getQuests", GEM),
            ("[Sending]", "getQuests2", CAPE),
        ] {
            list.borrow_mut().quest_loaded = false;
            list.borrow_mut().refuse_load = true;
            events.publish(&Event::SmartFoxDebug {
                line: format!("{prefix}: %xt%zm%{cmd}%1%7%, (len: 25)"),
            });
            list.borrow_mut().waiting.push(reward);
            drop_item(&events, &reward);
            settle().await;
            assert!(list.borrow().rejected.is_empty());
            assert_eq!(list.borrow().waiting.len(), 1);
            list.borrow_mut().quest_loaded = true;
            list.borrow_mut().reward = Some(reward.name);
            events.publish(&packet(json!({ "cmd": cmd })));
            settle().await;
            assert!(list.borrow().waiting.is_empty());
        }
        assert_eq!(list.borrow().accepted, ["Gem", "Cape"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn restoring_drop_rules_keeps_the_pending_pickup_until_its_reply() {
        let (list, events, rules, _quests) = start(vec![GEM, CAPE]);
        list.borrow_mut().delay_pickup = true;
        rules.send_modify(|state| state.config.reject_others = true);
        register(&rules, "Gem");
        let saved = rules.borrow().clone();
        register(&rules, "Cape");
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);

        rules.send_replace(saved);
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);

        list.borrow_mut().waiting.retain(|drop| drop.id != GEM.id);
        list.borrow_mut().delay_pickup = false;
        events.reply(&GEM, true);
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        assert_eq!(list.borrow().rejected, ["Cape"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_quest_edit_does_not_restart_the_pickup_deadline_or_mask_disconnects() {
        for disconnect in [false, true] {
            let (list, events, rules, quests) = start(vec![GEM]);
            list.borrow_mut().delay_pickup = true;
            register(&rules, "Gem");
            sleep(REPLY_TIMEOUT / 2).await;
            assert_eq!(events.loader.count("drops.accept"), 1);

            accept_rewards(&quests);
            settle().await;
            assert_eq!(events.loader.count("drops.accept"), 1);
            assert!(list.borrow().quest_items.is_empty());

            list.borrow_mut().waiting.clear();
            if disconnect {
                events.publish(&Event::Connection {
                    status: "OnConnectionLost".into(),
                });
            } else {
                sleep(REPLY_TIMEOUT / 2).await;
            }
            settle().await;
            assert_eq!(list.borrow().quest_items, ["Prize"]);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn resuming_before_a_pickup_reply_waits_for_it_then_checks_current_offers() {
        for success in [true, false] {
            let (list, events, rules, _quests) = start(vec![GEM]);
            list.borrow_mut().delay_pickup = true;
            register(&rules, "Gem");
            register(&rules, "Cape");
            settle().await;
            assert_eq!(events.loader.count("drops.accept"), 1);

            rules.send_modify(|state| state.config.enabled = false);
            settle().await;
            list.borrow_mut().waiting.push(CAPE);
            drop_item(&events, &CAPE);
            rules.send_modify(|state| state.config.enabled = true);
            settle().await;
            assert_eq!(events.loader.count("drops.accept"), 1);
            assert_eq!(events.loader.count("drops.getItems"), 1);

            if success {
                list.borrow_mut().waiting.retain(|drop| drop.id != GEM.id);
            }
            list.borrow_mut().delay_pickup = false;
            events.reply(&GEM, success);
            settle().await;
            assert_eq!(list.borrow().accepted, ["Cape"]);

            if success {
                list.borrow_mut().waiting.push(GEM);
                drop_item(&events, &GEM);
            } else {
                drop_item(&events, &ARMOR);
            }
            settle().await;
            assert_eq!(list.borrow().accepted, ["Cape", "Gem"]);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn pausing_keeps_only_the_receipt_until_the_original_deadline_or_disconnect() {
        for disconnect in [false, true] {
            let (list, events, rules, _quests) = start(vec![GEM]);
            list.borrow_mut().delay_pickup = true;
            register(&rules, "Gem");
            sleep(REPLY_TIMEOUT / 2).await;
            assert_eq!(events.loader.count("drops.accept"), 1);
            let before = events.loader.total_calls();

            rules.send_modify(|state| state.config.enabled = false);
            settle().await;
            assert_eq!(events.source.subscribers(), 1);
            if disconnect {
                events.publish(&Event::Connection {
                    status: "OnConnectionLost".into(),
                });
            } else {
                sleep(REPLY_TIMEOUT / 2).await;
            }
            settle().await;
            assert_eq!(events.source.subscribers(), 0);
            assert_eq!(events.loader.total_calls(), before);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_late_failure_after_timeout_retries_on_the_next_drop() {
        let (list, events, rules, _quests) = start(vec![GEM]);
        list.borrow_mut().delay_pickup = true;
        register(&rules, "Gem");
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        list.borrow_mut().waiting.clear();
        rules.send_modify(|state| state.config.enabled = false);
        sleep(REPLY_TIMEOUT).await;
        assert_eq!(events.source.subscribers(), 0);
        rules.send_modify(|state| state.config.enabled = true);
        settle().await;
        assert_eq!(events.loader.count("drops.getItems"), 2);
        list.borrow_mut().delay_pickup = false;
        list.borrow_mut().waiting.push(GEM);
        events.reply(&GEM, false);
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        drop_item(&events, &ARMOR);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);
        let before = events.loader.total_calls();
        drop_item(&events, &ARMOR);
        settle().await;
        assert_eq!(events.loader.total_calls(), before);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn an_unrelated_drop_retries_a_failed_pickup_until_it_succeeds() {
        let (list, events, rules, _quests) = start(vec![GEM]);
        list.borrow_mut().refuse_pickup = true;
        register(&rules, "Gem");
        settle().await;
        assert_eq!(events.loader.count("drops.accept"), 1);
        list.borrow_mut().refuse_pickup = false;
        drop_item(&events, &CAPE);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);
        let before = events.loader.total_calls();
        drop_item(&events, &ARMOR);
        settle().await;
        assert_eq!(events.loader.total_calls(), before);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn loaded_rewards_are_reused_and_unrelated_drops_skip_the_waiting_list() {
        let (list, events, _rules, quests) = start(vec![]);
        list.borrow_mut().quest_loaded = true;
        accept_rewards(&quests);
        settle().await;
        for _ in 0..2 {
            list.borrow_mut().waiting.push(PRIZE);
            drop_item(&events, &PRIZE);
            settle().await;
        }
        assert_eq!(list.borrow().accepted, ["Prize", "Prize"]);
        assert_eq!(events.loader.count("quests.getPresence"), 1);
        assert_eq!(events.loader.count("quests.getDropNames"), 1);
        assert_eq!(events.loader.count("drops.getItems"), 3);
        let before = events.loader.total_calls();
        list.borrow_mut().waiting.push(CAPE);
        drop_item(&events, &CAPE);
        settle().await;
        assert_eq!(events.loader.total_calls(), before);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn quest_names_refresh_after_reconnecting_and_retry_until_loaded() {
        let (list, events, _rules, quests) = start(vec![]);
        accept_rewards(&quests);
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        events.publish(&Event::Connection {
            status: "OnConnection".into(),
        });
        list.borrow_mut().quest_loaded = false;
        list.borrow_mut().refuse_load = true;
        drop_item(&events, &CAPE);
        settle().await;
        assert!(list.borrow().quest_items.is_empty());
        list.borrow_mut().quest_loaded = true;
        list.borrow_mut().waiting.push(PRIZE);
        drop_item(&events, &PRIZE);
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        assert_eq!(list.borrow().accepted, ["Prize"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn registered_drops_are_accepted_whenever_they_wait_and_others_are_left_alone() {
        let (list, events, rules, _quests) = start(vec![GEM, CAPE]);
        register(&rules, "gem");
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);

        list.borrow_mut().waiting.push(GEM);
        events.publish(&packet(json!({ "cmd": "dropItem", "items": {} })));
        settle().await;
        let list = list.borrow();
        assert_eq!(list.accepted, ["Gem", "Gem"]);
        assert!(list.rejected.is_empty());
        assert_eq!(list.waiting.len(), 1, "the unregistered cape still waits");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_drop_registered_while_another_is_accepted_is_not_rejected() {
        let (list, _events, rules, _quests) = start(vec![GEM, CAPE]);
        list.borrow_mut().register_on_accept = Some("Cape");
        rules.send_modify(|state| {
            register_items(&mut state.items, vec![ItemQuery::Name("Gem".into())]);
            state.config.reject_others = true;
        });
        settle().await;
        let list = list.borrow();
        assert_eq!(list.accepted, ["Gem", "Cape"]);
        assert!(list.rejected.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn the_config_accepts_by_kind_and_rejects_the_rest_only_when_asked() {
        let (list, _events, rules, _quests) = start(vec![GEM, CAPE, ARMOR]);
        rules.send_modify(|state| state.config.accept_ac = true);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Cape"]);
        assert!(list.borrow().rejected.is_empty());

        rules.send_modify(|state| state.config.reject_others = true);
        settle().await;
        assert_eq!(list.borrow().rejected, ["Gem", "Armor"]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_paused_config_keeps_its_registrations_and_resumes() {
        let (list, events, rules, _quests) = start(vec![GEM]);
        rules.send_modify(|state| {
            state.config.enabled = false;
            state.config.reject_others = true;
        });
        register(&rules, "Gem");
        settle().await;
        assert!(list.borrow().accepted.is_empty() && list.borrow().rejected.is_empty());

        rules.send_modify(|state| state.config.enabled = true);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);

        {
            let mut list = list.borrow_mut();
            list.loading = true;
            list.waiting.push(GEM);
        }
        events.publish(&packet(json!({ "cmd": "dropItem" })));
        settle().await;
        rules.send_modify(|state| state.config.enabled = false);
        list.borrow_mut().loading = false;
        sleep(Duration::from_secs(1)).await;
        assert_eq!(
            list.borrow().accepted,
            ["Gem"],
            "an accept waiting on the player is dropped when the rules pause"
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn registered_quest_rewards_are_accepted_when_the_quest_config_asks() {
        let (list, events, rules, quests) = start(Vec::new());
        let drop_prize = || {
            list.borrow_mut().waiting.push(PRIZE);
            events.publish(&packet(json!({ "cmd": "dropItem" })));
        };
        rules.send_modify(|state| state.config.reject_others = true);
        quests.send_modify(|state| {
            state.register([Registered {
                quest_id: 7,
                reward_item_id: None,
            }])
        });
        drop_prize();
        settle().await;
        assert_eq!(list.borrow().rejected, ["Prize"]);

        quests.send_modify(|state| state.config.accept_rewards = true);
        drop_prize();
        settle().await;
        assert_eq!(list.borrow().accepted, ["Prize"], "the quest loads first");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_drop_with_a_sound_rings_even_while_the_rules_are_paused() {
        let (list, events, rules, _quests) = start(Vec::new());
        register(&rules, "Gem");
        rules.send_modify(|state| {
            state.set_sound(&ItemQuery::Name("gem".into()), true);
            state.set_sound(&ItemQuery::Name("Cape".into()), true);
            state.config.enabled = false;
        });
        drop_item(&events, &CAPE);
        drop_item(&events, &GEM);
        settle().await;
        assert_eq!(list.borrow().rings, 1, "only shown drops ring");

        rules.send_modify(|state| state.unregister(&[ItemQuery::Name("GEM".into())]));
        drop_item(&events, &GEM);
        settle().await;
        assert_eq!(list.borrow().rings, 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_held_drop_waits_untouched_until_it_drops_again_or_leaves_the_list() {
        let (list, events, rules, _quests) = start(vec![GEM, CAPE]);
        rules.send_modify(|state| {
            register_items(&mut state.items, vec![ItemQuery::Name("Gem".into())]);
            state.config.reject_others = true;
            state.held = vec![1];
        });
        settle().await;
        assert!(list.borrow().accepted.is_empty());
        assert_eq!(list.borrow().rejected, ["Cape"]);
        assert_eq!(rules.borrow().held, [1]);

        drop_item(&events, &GEM);
        settle().await;
        assert_eq!(list.borrow().accepted, ["Gem"]);
        assert!(rules.borrow().held.is_empty());

        rules.send_modify(|state| state.held = vec![1]);
        settle().await;
        assert!(
            rules.borrow().held.is_empty(),
            "a hold ends once its drop leaves the list"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn turning_on_quest_rewards_reports_the_waiting_drops_nothing_else_picks_up() {
        let list = Rc::new(RefCell::new(List {
            waiting: vec![GEM, CAPE, PRIZE],
            ..List::default()
        }));
        let loader = fake(
            list,
            Rc::new(watch::channel(DropRegistryState::default()).0),
            Rc::new(Events::default()),
        );
        let mut drops = DropRegistryState::default();
        register_items(&mut drops.items, vec![ItemQuery::Name("Gem".into())]);
        drops.config.accept_ac = true;
        let before = quests::QuestRegistryState {
            quests: vec![Registered {
                quest_id: 7,
                reward_item_id: None,
            }],
            ..quests::QuestRegistryState::default()
        };
        let mut after = before.clone();
        after.config.accept_rewards = true;
        let names = |waiting: Vec<Waiting>| -> Vec<String> {
            waiting.into_iter().map(|waiting| waiting.name).collect()
        };

        let waiting = newly_taken(&loader, &drops, &before, &after).await;
        assert_eq!(waiting.map(names), Ok(vec!["Prize".to_owned()]));
        assert_eq!(loader.count("quests.get"), 0);
        let waiting = newly_taken(&loader, &drops, &after, &after).await;
        assert_eq!(waiting.map(names), Ok(Vec::new()), "already picked up");

        drops.held = vec![4];
        let waiting = newly_taken(&loader, &drops, &before, &after).await;
        assert_eq!(waiting.map(names), Ok(Vec::new()), "held drops stay");

        drops.held.clear();
        drops.config.enabled = false;
        let waiting = newly_taken(&loader, &drops, &before, &after).await;
        assert_eq!(waiting.map(names), Ok(Vec::new()), "nothing is picked up");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_beep_on_a_quest_item_rings_only_while_its_quest_box_is_ticked() {
        let (list, events, rules, quests) = start(Vec::new());
        accept_rewards(&quests);
        rules.send_modify(|state| state.set_sound(&ItemQuery::Name("prize".into()), true));
        settle().await;
        assert_eq!(list.borrow().quest_items, ["Prize"]);
        drop_item(&events, &PRIZE);
        settle().await;
        assert_eq!(list.borrow().rings, 1);

        quests.send_modify(|state| state.config.accept_rewards = false);
        settle().await;
        assert!(list.borrow().quest_items.is_empty());
        drop_item(&events, &PRIZE);
        settle().await;
        assert_eq!(
            list.borrow().rings,
            1,
            "its pill is gone, so it stays quiet"
        );
    }
}
