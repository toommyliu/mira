use std::time::Duration;

use serde::Serialize;
use tokio::{sync::watch, time::sleep};

use crate::{
    bridge::{BridgeError, Event, Loader, Subscription},
    domain::{
        self, bank,
        inventory::{self, ItemQuery},
        player, same_name,
    },
};

const CHECK_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BoostConfig {
    pub(crate) enabled: bool,
}

impl Default for BoostConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct BoostRegistryState {
    pub(crate) items: Vec<ItemQuery>,
    pub(crate) config: BoostConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Owned {
    pub(crate) name: String,
    pub(crate) kind: player::Boost,
    pub(crate) quantity: i32,
    pub(crate) banked: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Taken {
    pub(crate) usable: Vec<ItemQuery>,
    pub(crate) missed: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Fetched {
    NotReady,
    InventoryOnly(Vec<Owned>),
    All(Vec<Owned>),
}

pub(crate) async fn fetch(loader: &impl Loader) -> Result<Fetched, BridgeError> {
    if !domain::ready(loader)? {
        return Ok(Fetched::NotReady);
    }
    let carried = inventory::boost_items(loader)?
        .into_iter()
        .map(|item| (item, false));
    let bank = bank::boost_items(loader).await?;
    let bank_loaded = bank.is_some();
    let banked = bank.into_iter().flatten().map(|item| (item, true));
    let mut owned: Vec<Owned> = Vec::new();
    for (item, banked) in carried.chain(banked) {
        if owned.iter().any(|known| same_name(&known.name, &item.name)) {
            continue;
        }
        owned.push(Owned {
            name: item.name,
            kind: item.kind,
            quantity: item.quantity,
            banked,
        });
    }
    owned.sort_by_cached_key(|boost| (boost.kind, boost.name.to_lowercase()));
    Ok(if bank_loaded {
        Fetched::All(owned)
    } else {
        Fetched::InventoryOnly(owned)
    })
}

pub(crate) async fn take(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    picked: Vec<Owned>,
) -> Result<Taken, BridgeError> {
    let mut taken = Taken {
        usable: Vec::new(),
        missed: Vec::new(),
    };
    for boost in picked {
        let query = ItemQuery::Name(boost.name.as_str().into());
        if !boost.banked || bank::withdraw(loader, &subscribe, &query).await? {
            taken.usable.push(query);
        } else {
            taken.missed.push(boost.name);
        }
    }
    Ok(taken)
}

pub(crate) async fn run(
    loader: impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    mut state: watch::Receiver<BoostRegistryState>,
) {
    let mut warned = Vec::new();
    loop {
        let current = state.borrow_and_update().clone();
        let active = current.config.enabled && !current.items.is_empty();
        if active
            && let Err(error) =
                settle(&loader, &subscribe, &state, &current.items, &mut warned).await
        {
            tracing::debug!(%error, "registered boosts skipped a check");
        }
        tokio::select! {
            changed = state.changed() => if changed.is_err() {
                return;
            },
            () = sleep(CHECK_EVERY), if active => {}
        }
    }
}

async fn settle(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    state: &watch::Receiver<BoostRegistryState>,
    items: &[ItemQuery],
    warned: &mut Vec<ItemQuery>,
) -> Result<(), BridgeError> {
    let mut check_readiness = true;
    let mut checked = Vec::new();
    for query in items {
        if check_readiness {
            if state.has_changed().unwrap_or(true) || !domain::ready(loader)? {
                return Ok(());
            }
            check_readiness = false;
        }
        let Some(item) = inventory::item(loader, query)? else {
            continue;
        };
        let Some(kind) = item.boost() else {
            if !warned.iter().any(|known| known.same(query)) {
                tracing::warn!(?query, "a registered boost isn't a boost item");
                warned.push(query.clone());
            }
            continue;
        };
        if checked.contains(&kind) || loader.boost_uses().pending(kind) {
            continue;
        }
        checked.push(kind);
        if !player::has_boost(loader, kind)? {
            inventory::use_ready_item(loader, subscribe, &item).await?;
            check_readiness = true;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use futures::FutureExt as _;
    use mira_protocol::packet::inventory::REPLY_TIMEOUT;
    use serde_json::json;
    use tokio::task::LocalSet;

    use super::*;
    use crate::{
        automation::{register_items, settings::Automation},
        bridge::{BoostUses, Events, Moves, Value},
        domain::testing::{FakeLoader, packet, readiness, selects, value},
        ids::RunId,
        net::PlayerNetwork,
        session::{Session, tests::connection},
    };

    const ITEMS: [(f64, &str, &str, &str); 4] = [
        (1.0, "Short XP Boost", "ServerUse", "xpboost::20"),
        (2.0, "Long XP Boost", "ServerUse", "xpboost::60"),
        (3.0, "Gold Boost", "ServerUse", "gboost::60"),
        (4.0, "Potion", "Item", ""),
    ];

    #[derive(Default)]
    struct Avatar {
        events: Rc<Events>,
        active: Vec<String>,
        used: Vec<&'static str>,
        reply_delay: Duration,
        loading: bool,
        calls: usize,
    }

    fn start(active: &[&str]) -> (Rc<RefCell<Avatar>>, watch::Sender<BoostRegistryState>) {
        let avatar = Rc::new(RefCell::new(Avatar {
            active: active.iter().map(|kind| (*kind).to_owned()).collect(),
            ..Avatar::default()
        }));
        let events = avatar.borrow().events.clone();
        let (state, publisher) = (avatar.clone(), events.clone());
        let loader = FakeLoader::new(move |callback, args| {
            let mut avatar = state.borrow_mut();
            avatar.calls += 1;
            let find = || {
                ITEMS
                    .iter()
                    .find(|(id, name, ..)| selects(&args[0], *id, name))
            };
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, !avatar.loading),
                "inventory.getItem" => match find() {
                    Some((id, name, category, link)) => Value::Object(
                        [
                            ("itemId", Value::Number(*id)),
                            ("name", Value::String((*name).into())),
                            ("category", Value::String((*category).into())),
                            ("link", Value::String((*link).into())),
                        ]
                        .into_iter()
                        .map(|(key, value)| (key.to_owned(), value))
                        .collect(),
                    ),
                    None => Value::Null,
                },
                "player.hasActiveBoost" => {
                    let [Value::String(kind)] = args else {
                        panic!("hasActiveBoost needs a kind: {args:?}");
                    };
                    Value::Bool(avatar.active.contains(kind))
                }
                "inventory.use" => {
                    let (id, name, _, link) = find().expect("only owned items are used");
                    avatar.used.push(name);
                    let kind = if link.starts_with("xpboost") {
                        "xp"
                    } else {
                        "gold"
                    };
                    let delay = avatar.reply_delay;
                    let state = state.clone();
                    let publisher = publisher.clone();
                    tokio::task::spawn_local(async move {
                        sleep(delay).await;
                        state.borrow_mut().active.push(kind.into());
                        publisher.publish(&packet(json!({
                            "cmd": "turnIn", "sItems": format!("{id}:1")
                        })));
                    });
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        let (settings, receiver) = watch::channel(BoostRegistryState::default());
        let subscriber = events.clone();
        tokio::task::spawn_local(run(
            loader,
            move |wants| subscriber.subscribe(wants),
            receiver,
        ));
        (avatar, settings)
    }

    fn register(state: &watch::Sender<BoostRegistryState>, names: &[&str]) {
        state.send_modify(|state| {
            register_items(
                &mut state.items,
                names
                    .iter()
                    .map(|name| ItemQuery::Name((*name).into()))
                    .collect(),
            )
        });
    }

    struct Tab {
        game: Session,
        used: RefCell<Vec<i32>>,
        next_send: Cell<Result<bool, BridgeError>>,
    }

    impl Loader for Tab {
        fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
            match callback {
                "player.getReadiness" => Ok(readiness(true, true, true)),
                "inventory.use" => {
                    let id = (1..=4)
                        .find(|id| selects(&args[0], f64::from(*id), ""))
                        .unwrap();
                    self.used.borrow_mut().push(id);
                    self.next_send.replace(Ok(true)).map(Value::Bool)
                }
                _ => self.game.call(callback, args),
            }
        }

        fn moves(&self) -> &Moves {
            self.game.moves()
        }

        fn boost_uses(&self) -> &BoostUses {
            self.game.boost_uses()
        }
    }

    impl Tab {
        fn new() -> Rc<Self> {
            let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
            let tab = Rc::new(Self {
                game: Session::lite(network.open(tokio::runtime::Handle::current()).unwrap()),
                used: RefCell::default(),
                next_send: Cell::new(Ok(true)),
            });
            tab.load_inventory();
            tab
        }

        fn load_inventory(&self) {
            self.game.publish_for_test(packet(json!({"cmd": "loadInventoryBig", "items": [
                {"ItemID": 1, "sName": "Short XP", "sType": "ServerUse", "sLink": "xpboost::20", "iQty": 1},
                {"ItemID": 2, "sName": "Long XP", "sType": "ServerUse", "sLink": "xpboost::60", "iQty": 2},
                {"ItemID": 3, "sName": "Gold", "sType": "ServerUse", "sLink": "gboost::60", "iQty": 2},
                {"ItemID": 4, "sName": "Tonic", "sType": "ServerUse", "sLink": "tonic", "iQty": 2}
            ]})));
        }

        fn renew(self: &Rc<Self>, settings: &Automation) -> tokio::task::JoinHandle<()> {
            let events = self.game.clone();
            tokio::task::spawn_local(run(
                self.clone(),
                move |wants| events.subscribe(wants),
                settings.watch_boosts(),
            ))
        }

        async fn use_item(&self, item_id: i32) -> Result<bool, BridgeError> {
            inventory::use_item(
                self,
                |wants| self.game.subscribe(wants),
                &ItemQuery::ItemId { item_id },
            )
            .await
        }

        fn turn_in(&self, item_id: i32) {
            self.game.publish_for_test(packet(
                json!({"cmd": "turnIn", "sItems": format!("{item_id}:1")}),
            ));
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn an_inactive_boost_is_renewed_with_the_first_registered_item_of_its_kind() {
        let (avatar, state) = start(&["gold"]);
        register(
            &state,
            &[
                "Potion",
                "Long XP Boost",
                "Short XP Boost",
                "Gold Boost",
                "Missing",
            ],
        );
        sleep(CHECK_EVERY * 3).await;
        assert_eq!(avatar.borrow().used, ["Long XP Boost"]);

        avatar.borrow_mut().active.clear();
        sleep(CHECK_EVERY + Duration::from_millis(50)).await;
        assert_eq!(
            avatar.borrow().used,
            ["Long XP Boost", "Long XP Boost", "Gold Boost"]
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn ending_a_run_during_renewal_spends_only_one_boost_before_activation() {
        let tab = Tab::new();
        let settings = Automation::default();
        let run_id = RunId(1);
        settings.update_boosts(|state| state.items.push(ItemQuery::Name("Long XP".into())));
        settings.edit_boosts(Some(run_id), |state| {
            state.items.push(ItemQuery::Name("Gold".into()))
        });
        let task = tab.renew(&settings);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(*tab.used.borrow(), [2]);
        assert_eq!(tab.use_item(1).await, Ok(false));
        settings.end_run(run_id);
        tab.turn_in(2);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(*tab.used.borrow(), [2]);
        assert_eq!(
            inventory::quantity(&tab.game, &ItemQuery::ItemId { item_id: 2 }),
            Ok(1)
        );
        tab.game.publish_for_test(packet(
            json!({"cmd": "xpboost", "op": "+", "iSecsLeft": 1200}),
        ));
        sleep(CHECK_EVERY * 2).await;
        drop(settings);
        task.await.unwrap();
        assert_eq!(*tab.used.borrow(), [2]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn restoring_renewal_after_scripted_consumption_waits_for_activation() {
        let tab = Tab::new();
        let settings = Automation::default();
        let run_id = RunId(1);
        settings.update_boosts(|state| {
            state.items = vec![
                ItemQuery::Name("Short XP".into()),
                ItemQuery::Name("Long XP".into()),
            ];
        });
        settings.edit_boosts(Some(run_id), |state| state.config.enabled = false);
        let task = tab.renew(&settings);
        let (used, ()) = tokio::join!(
            biased;
            tab.use_item(1),
            async {
                sleep(REPLY_TIMEOUT - Duration::from_millis(100)).await;
                assert_eq!(*tab.used.borrow(), [1]);
                tab.turn_in(1);
            }
        );
        assert_eq!(used, Ok(true));
        sleep(Duration::from_millis(200)).await;
        settings.end_run(run_id);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(*tab.used.borrow(), [1]);
        assert_eq!(
            inventory::quantity(&tab.game, &ItemQuery::ItemId { item_id: 2 }),
            Ok(2)
        );
        tab.game.publish_for_test(packet(
            json!({"cmd": "xpboost", "op": "+", "iSecsLeft": 1200}),
        ));
        sleep(CHECK_EVERY * 2).await;
        drop(settings);
        task.await.unwrap();
        assert_eq!(*tab.used.borrow(), [1]);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_a_script_keeps_its_sent_boost_pending_only_on_that_tab() {
        let tab = Tab::new();
        let other = Tab::new();
        assert!(tab.use_item(1).now_or_never().is_none());
        assert_eq!(tab.use_item(2).await, Ok(false));
        assert!(other.use_item(1).now_or_never().is_none());
        assert_eq!(*other.used.borrow(), [1]);
        assert_eq!(*tab.used.borrow(), [1]);

        // The script stopped waiting before the turn-in arrived.
        sleep(REPLY_TIMEOUT + Duration::from_millis(100)).await;
        tab.turn_in(1);
        other.turn_in(2);
        sleep(Duration::from_millis(200)).await;
        assert_eq!(tab.use_item(2).await, Ok(false));
        assert!(other.use_item(2).now_or_never().is_none());
        assert_eq!(*other.used.borrow(), [1, 2]);
        assert!(tab.use_item(3).now_or_never().is_none());
        assert_eq!(*tab.used.borrow(), [1, 3]);
        sleep(CHECK_EVERY).await;
        assert!(tab.use_item(2).now_or_never().is_none());
        assert_eq!(*tab.used.borrow(), [1, 3, 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_and_failed_boost_sends_can_retry_immediately() {
        let tab = Tab::new();
        tab.next_send.set(Ok(false));
        assert_eq!(tab.use_item(1).await, Ok(false));
        tab.next_send.set(Err(BridgeError::Stopped));
        assert_eq!(tab.use_item(2).await, Err(BridgeError::Stopped));
        let (used, ()) = tokio::join!(biased; tab.use_item(1), async { tab.turn_in(1) });
        assert_eq!(used, Ok(true));
        assert_eq!(*tab.used.borrow(), [1, 2, 1]);
    }

    #[tokio::test(start_paused = true)]
    async fn non_boost_server_items_can_be_used_back_to_back() {
        let tab = Tab::new();
        for _ in 0..2 {
            let (used, ()) = tokio::join!(biased; tab.use_item(4), async { tab.turn_in(4) });
            assert_eq!(used, Ok(true));
        }
        assert_eq!(*tab.used.borrow(), [4, 4]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn changing_items_defers_only_the_consumed_kind_until_the_next_check() {
        let (avatar, state) = start(&[]);
        register(&state, &["Short XP Boost"]);
        sleep(Duration::from_millis(10)).await;
        avatar.borrow_mut().active.clear();
        state.send_modify(|state| state.items.clear());
        sleep(Duration::from_millis(10)).await;
        register(&state, &["Long XP Boost", "Gold Boost"]);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(avatar.borrow().used, ["Short XP Boost", "Gold Boost"]);
        sleep(CHECK_EVERY).await;
        assert_eq!(
            avatar.borrow().used,
            ["Short XP Boost", "Gold Boost", "Long XP Boost"]
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_new_session_can_renew_the_same_kind_immediately() {
        let tab = Tab::new();
        let settings = Automation::default();
        settings.update_boosts(|state| state.items.push(ItemQuery::Name("Short XP".into())));
        let task = tab.renew(&settings);
        sleep(Duration::from_millis(10)).await;
        tab.turn_in(1);
        sleep(Duration::from_millis(10)).await;
        tab.game.publish_for_test(connection("OnConnection"));
        tab.load_inventory();
        settings.update_boosts(|state| state.items.push(ItemQuery::Name("Long XP".into())));
        sleep(Duration::from_millis(10)).await;
        assert_eq!(*tab.used.borrow(), [1, 1]);
        tab.game.publish_for_test(connection("OnConnectionLost"));
        drop(settings);
        task.await.unwrap();
        tab.load_inventory();
        assert!(tab.use_item(2).now_or_never().is_none());
        assert_eq!(*tab.used.borrow(), [1, 1, 2]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_timed_out_use_can_retry_on_an_edit_without_an_extra_delay() {
        let (avatar, state) = start(&[]);
        avatar.borrow_mut().reply_delay = REPLY_TIMEOUT * 2;
        register(&state, &["Short XP Boost"]);
        sleep(Duration::from_millis(10)).await;
        register(&state, &["Long XP Boost"]);
        sleep(REPLY_TIMEOUT).await;
        assert_eq!(avatar.borrow().used, ["Short XP Boost", "Short XP Boost"]);
    }

    #[tokio::test(start_paused = true)]
    async fn changing_boosts_during_a_use_finishes_only_the_pending_use() {
        for disable in [true, false] {
            LocalSet::new()
                .run_until(async {
                    let (avatar, state) = start(&[]);
                    avatar.borrow_mut().reply_delay = Duration::from_millis(100);
                    register(&state, &["Long XP Boost", "Gold Boost"]);
                    sleep(Duration::from_millis(10)).await;
                    assert_eq!(avatar.borrow().used, ["Long XP Boost"]);
                    state.send_modify(|state| {
                        if disable {
                            state.config.enabled = false;
                        } else {
                            state.items.truncate(1);
                        }
                    });
                    sleep(CHECK_EVERY * 2).await;
                    assert_eq!(avatar.borrow().used, ["Long XP Boost"]);
                    if disable {
                        assert_eq!(avatar.borrow().calls, 4);
                        assert_eq!(avatar.borrow().events.subscribers(), 0);
                    }
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn losing_readiness_during_a_use_stops_the_scan_until_the_next_tick() {
        let (avatar, state) = start(&[]);
        avatar.borrow_mut().reply_delay = Duration::from_millis(100);
        register(&state, &["Long XP Boost", "Gold Boost"]);
        sleep(Duration::from_millis(10)).await;
        avatar.borrow_mut().loading = true;
        let calls = avatar.borrow().calls;
        assert_eq!(calls, 4);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(avatar.borrow().used, ["Long XP Boost"]);
        assert_eq!(avatar.borrow().calls - calls, 1);
        avatar.borrow_mut().loading = false;
        sleep(CHECK_EVERY).await;
        assert_eq!(avatar.borrow().used, ["Long XP Boost", "Gold Boost"]);
    }

    fn item_row(id: f64, name: &str, link: &str, quantity: f64) -> Value {
        value(json!({
            "itemId": id, "name": name, "category": "ServerUse", "link": link, "quantity": quantity
        }))
    }

    fn owned_boost(name: &str, kind: player::Boost, quantity: i32, banked: bool) -> Owned {
        Owned {
            name: name.into(),
            kind,
            quantity,
            banked,
        }
    }

    #[tokio::test]
    async fn fetching_lists_owned_boosts_by_kind_and_where_they_are() {
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "bank.isLoaded" => Value::Bool(true),
                "inventory.getBoostCandidates" => Value::List(vec![
                    item_row(1.0, "Short XP Boost", "xpboost::20", 3.0),
                    item_row(4.0, "Potion", "tonic", 9.0),
                    item_row(3.0, "Gold Boost", "gboost::60", 1.0),
                    item_row(6.0, "GOLD BOOST", "gboost::20", 5.0),
                ]),
                "bank.getBoostCandidates" => Value::List(vec![
                    item_row(3.0, " gold boost ", "gboost::60", 8.0),
                    item_row(2.0, "Long XP Boost", "xpboost::60", 7.0),
                    item_row(2.0, "LONG XP BOOST", "xpboost::60", 1.0),
                    item_row(5.0, "Class Boost", "cpboost::60", 2.0),
                ]),
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(
            fetch(&loader).await,
            Ok(Fetched::All(vec![
                owned_boost("Gold Boost", player::Boost::Gold, 1, false),
                owned_boost("Long XP Boost", player::Boost::Xp, 7, true),
                owned_boost("Short XP Boost", player::Boost::Xp, 3, false),
                owned_boost("Class Boost", player::Boost::ClassPoints, 2, true),
            ]))
        );
        assert_eq!(loader.count("inventory.getBoostCandidates"), 1);
        assert_eq!(loader.count("bank.getBoostCandidates"), 1);
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test]
    async fn fetching_validates_ids_and_matches_the_exact_boost_link_prefix() {
        let loader = FakeLoader::new(|callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "inventory.getBoostCandidates" => Value::List(vec![
                    item_row(0.0, "Invalid", "xpboost::60", 3.0),
                    item_row(1.5, "Fractional", "gboost::60", 2.0),
                    item_row(2.0, "Similar", "xpboostextra::60", 3.0),
                    item_row(3.0, "No duration", "CPBOOST", 4.0),
                ]),
                "bank.isLoaded" => Value::Bool(true),
                "bank.getBoostCandidates" => value(json!([
                    {"itemId":4, "name":"Rep", "category":"sErVeRuSe", "link":" RepBoost ::60"},
                    {"itemId":5, "name":"Padded", "category":" ServerUse ", "link":"xpboost::60"}
                ])),
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(
            fetch(&loader).await,
            Ok(Fetched::All(vec![
                owned_boost("Rep", player::Boost::Rep, 0, true),
                owned_boost("No duration", player::Boost::ClassPoints, 4, false),
            ]))
        );
    }

    #[tokio::test]
    async fn fetching_before_the_avatar_is_ready_skips_both_lists() {
        let loader = FakeLoader::new(|callback, _| {
            assert_eq!(callback, "player.getReadiness");
            Ok(readiness(true, true, false))
        });
        assert_eq!(fetch(&loader).await, Ok(Fetched::NotReady));
        assert_eq!(loader.total_calls(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn fetching_keeps_carried_boosts_on_bank_timeout_and_propagates_load_errors() {
        let mut loads = [Ok(Value::Null), Err(BridgeError::Stopped)].into_iter();
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "inventory.getBoostCandidates" => {
                    Value::List(vec![item_row(1.0, "XP", "xpboost::20", 3.0)])
                }
                "bank.isLoaded" => Value::Bool(false),
                "bank.loadItems" => loads.next().unwrap()?,
                other => panic!("unexpected call {other}"),
            })
        });
        let started = tokio::time::Instant::now();
        assert_eq!(
            fetch(&loader).await,
            Ok(Fetched::InventoryOnly(vec![owned_boost(
                "XP",
                player::Boost::Xp,
                3,
                false
            )]))
        );
        assert_eq!(started.elapsed(), Duration::from_secs(10));
        assert_eq!(loader.count("bank.loadItems"), 1);
        assert_eq!(fetch(&loader).await, Err(BridgeError::Stopped));
        assert_eq!(loader.count("inventory.getBoostCandidates"), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn taking_withdraws_banked_picks_and_reports_the_ones_left_in_the_bank() {
        let events = Rc::new(Events::default());
        let publisher = events.clone();
        let bank = [(2.0, "Long XP Boost"), (5.0, "Class Boost")];
        let loader = FakeLoader::new(move |callback, args| {
            let find = || bank.iter().find(|(id, name)| selects(&args[0], *id, name));
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "bank.isLoaded" => Value::Bool(true),
                "bank.getItem" => find().map_or(Value::Null, |(id, name)| {
                    item_row(*id, name, "xpboost::60", 1.0)
                }),
                "bank.withdraw" => {
                    let (id, name) = find().expect("only banked boosts are withdrawn");
                    if *name == "Long XP Boost" {
                        publisher.publish(&packet(json!({
                            "cmd": "bankToInv", "ItemID": id.to_string()
                        })));
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        let taken = take(
            &loader,
            |wants| events.subscribe(wants),
            vec![
                owned_boost("Short XP Boost", player::Boost::Xp, 3, false),
                owned_boost("Long XP Boost", player::Boost::Xp, 7, true),
                owned_boost("Class Boost", player::Boost::ClassPoints, 2, true),
            ],
        )
        .await;
        assert_eq!(
            taken,
            Ok(Taken {
                usable: vec![
                    ItemQuery::Name("Short XP Boost".into()),
                    ItemQuery::Name("Long XP Boost".into()),
                ],
                missed: vec!["Class Boost".into()],
            })
        );
        assert_eq!(loader.count("bank.withdraw"), 2);
    }
}
