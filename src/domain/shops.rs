use std::time::Duration;

pub(crate) use mira_protocol::model::shops::{FactionRequirement, Shop, ShopItem};
use mira_protocol::packet::shops::LoadShopPacket;
pub(crate) use mira_protocol::packet::shops::{BuyItemPacket, EnhanceItemPacket, SellItemPacket};
use serde::Deserialize;

use super::{
    POLL, Readiness,
    combat::selector,
    enhancements::{self, EnhancementKind, Slot},
    inventory::{ItemQuery, by_id, item_count, list, ready_item, reply, row},
    player,
    rooms::{self, Rooms},
    wait::{self, Waited},
    wait_for_action, wait_until_ready,
};
use crate::bridge::{self, BridgeError, Event, GameAction, Loader, Packets, Subscription, Value};

const LOAD_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum ShopItemQuery {
    ShopItemId {
        #[serde(rename = "shopItemId")]
        shop_item_id: i32,
    },
    Item(ItemQuery),
}

impl ShopItemQuery {
    fn selector(&self) -> Value {
        match self {
            ShopItemQuery::ShopItemId { shop_item_id } => {
                selector("shopItemId", Value::Number(f64::from(*shop_item_id)))
            }
            ShopItemQuery::Item(query) => query.selector(),
        }
    }
}

fn item_from(value: Value) -> Option<ShopItem> {
    let mut item = row(value)?;
    let requirements = list(&mut item.0, "requirements")
        .into_iter()
        .filter_map(|value| item_count(&row(value)?))
        .collect();
    let faction = item.0.remove("faction").and_then(row).and_then(|faction| {
        Some(FactionRequirement {
            id: faction.positive("id")?,
            name: faction.text("name"),
            rep: faction.integer("rep").unwrap_or(0),
        })
    });
    let category = item.text("category");
    let enhancement = if category.eq_ignore_ascii_case("enhancement") {
        Slot::of(&item.text("slot")).map(|slot| {
            (
                slot,
                EnhancementKind {
                    pattern_id: item.integer("patternId").unwrap_or(0),
                    proc_id: item.integer("procId").unwrap_or(0),
                },
            )
        })
    } else {
        None
    };
    Some(ShopItem {
        shop_item_id: item.positive("shopItemId")?,
        item_id: item.positive("itemId")?,
        name: item.text("name"),
        description: item.text("description"),
        category,
        quantity: item.integer("quantity").unwrap_or(1),
        max_stack: item.integer("maxStack").unwrap_or(1),
        cost: item.integer("cost").unwrap_or(0),
        coins: item.flag("coins"),
        member: item.flag("member"),
        level: item.integer("level").unwrap_or(0),
        faction,
        requirements,
        enhancement,
    })
}

fn shop_from(value: Value) -> Option<Shop> {
    let mut shop = row(value)?;
    let items = list(&mut shop.0, "items")
        .into_iter()
        .filter_map(item_from)
        .collect();
    Some(Shop {
        id: shop.positive("id")?,
        name: shop.text("name"),
        merge: shop.flag("merge"),
        limited: shop.flag("limited"),
        house: shop.flag("house"),
        items,
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "returns the shop with its full catalog"
)]
pub(crate) fn current(loader: &impl Loader) -> Result<Option<Shop>, BridgeError> {
    Ok(shop_from(bridge::shops::get_shop(loader)?))
}

pub(crate) fn item(
    loader: &impl Loader,
    query: &ShopItemQuery,
) -> Result<Option<ShopItem>, BridgeError> {
    Ok(item_from(bridge::shops::get_item(
        loader,
        query.selector(),
    )?))
}

pub(crate) fn can_buy(
    loader: &impl Loader,
    query: &ShopItemQuery,
    quantity: i32,
) -> Result<bool, BridgeError> {
    bridge::shops::can_buy_item(loader, query.selector(), Some(quantity))
}

pub(crate) fn max_buy_quantity(
    loader: &impl Loader,
    query: &ShopItemQuery,
) -> Result<i32, BridgeError> {
    bridge::shops::get_max_buy_quantity(loader, query.selector())
}

pub(crate) async fn load(
    loader: &impl Loader,
    subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription,
    shop_id: i32,
) -> Result<bool, BridgeError> {
    if shop_id <= 0 || !wait_until_ready(loader).await? {
        return Ok(false);
    }
    if bridge::shops::is_open(loader, Some(shop_id))? {
        return Ok(true);
    }
    if !wait_for_action(loader, GameAction::LoadShop).await? {
        return Ok(false);
    }
    // The client's popup ignores fOpen("Shop") while it already shows a shop, so another open
    // shop would stay on screen after this one loads.
    bridge::shops::close(loader, None)?;
    let changes = subscribe(Packets::<LoadShopPacket>::wants);
    bridge::shops::load(loader, shop_id)?;
    let opened = wait::until(
        changes,
        Some(LOAD_TIMEOUT),
        // A matching reply can reach the bridge just before the popup appears.
        wait::Recheck {
            quiet: wait::RECHECK,
            after_packet: POLL,
        },
        |event| {
            matches!(event, Event::ExtensionResponse { packet }
            if packet.read::<LoadShopPacket>()
                .and_then(|reply| reply.shopinfo.as_ref()?.id)
                .is_none_or(|id| id == shop_id))
        },
        || {
            if super::readiness(loader)? == Readiness::Offline {
                return Ok(Some(false));
            }
            Ok(bridge::shops::is_open(loader, Some(shop_id))?.then_some(true))
        },
    )
    .await?;
    Ok(opened == Waited::Ready(true))
}

pub(crate) async fn load_hair_shop(
    loader: &impl Loader,
    shop_id: i32,
) -> Result<bool, BridgeError> {
    if shop_id <= 0
        || !wait_until_ready(loader).await?
        || !wait_for_action(loader, GameAction::LoadHairShop).await?
    {
        return Ok(false);
    }
    bridge::shops::load_hair_shop(loader, shop_id)?;
    Ok(true)
}

pub(crate) async fn open_armor_customizer(loader: &impl Loader) -> Result<bool, BridgeError> {
    if !wait_until_ready(loader).await? {
        return Ok(false);
    }
    bridge::shops::open_armor_customizer(loader)?;
    Ok(true)
}

pub(crate) async fn buy(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ShopItemQuery,
    quantity: i32,
) -> Result<bool, BridgeError> {
    if quantity < 1 || !wait_until_ready(loader).await? {
        return Ok(false);
    }
    let Some(listing) = item(loader, query)? else {
        return Ok(false);
    };
    if !wait_for_action(loader, GameAction::BuyItem).await? {
        return Ok(false);
    }
    let replies = Packets::<BuyItemPacket>::subscribe(subscribe);
    let selector = ShopItemQuery::ShopItemId {
        shop_item_id: listing.shop_item_id,
    }
    .selector();
    if !bridge::shops::buy(loader, selector, Some(quantity))? {
        return Ok(false);
    }
    if let Some(receipt) = loader.purchase_receipt() {
        return Ok(reply(&replies, |_| receipt.result()).await);
    }
    Ok(reply(&replies, |packet| {
        packet
            .item_id
            .is_none_or(|item_id| item_id == listing.item_id)
            .then_some(packet.success)
    })
    .await)
}

pub(crate) async fn sell(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    quantity: Option<i32>,
) -> Result<bool, BridgeError> {
    if quantity.is_some_and(|quantity| quantity < 1) {
        return Ok(false);
    }
    let Some(item) = ready_item(loader, query).await? else {
        return Ok(false);
    };
    let Some(char_item_id) = item.char_item_id else {
        return Ok(false);
    };
    if !wait_for_action(loader, GameAction::SellItem).await? {
        return Ok(false);
    }
    let replies = Packets::<SellItemPacket>::subscribe(subscribe);
    if !bridge::shops::sell(loader, by_id(item.item_id), quantity)? {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        (packet.char_item_id == Some(char_item_id)).then_some(true)
    })
    .await)
}

pub(crate) async fn enhance_item(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    query: &ItemQuery,
    rooms: Rooms,
    enhancement: &str,
    special: Option<&str>,
) -> Result<bool, BridgeError> {
    let Some(item) = ready_item(loader, query).await? else {
        return Ok(false);
    };
    let Some(slot) = item.enhancement_slot() else {
        return Ok(false);
    };
    let Some(strategy) = enhancements::resolve(slot, enhancement, special) else {
        return Ok(false);
    };
    let level = bridge::player::get_level(loader)?;
    let applied = item.enhancement_level(strategy.kind);
    if applied.is_some_and(|applied| applied >= level) {
        return Ok(true);
    }
    if let Some(map) = strategy.map()
        && let Some(area) = rooms::destination(loader, map, rooms)?
        && !player::transfer(loader, &subscribe, &area, None, None).await?
    {
        return Ok(false);
    }
    if !load(loader, &subscribe, strategy.shop_id(level)).await? {
        return Ok(false);
    }
    let member = bridge::player::is_member(loader)?;
    let mut candidates: Vec<ShopItem> = current(loader)?
        .map_or_else(Vec::new, |shop| shop.items)
        .into_iter()
        .filter(|listing| {
            listing.enhancement == Some((slot, strategy.kind))
                && (member || !listing.member)
                && listing.level <= level
        })
        .collect();
    candidates.sort_by_key(|listing| {
        (
            std::cmp::Reverse(listing.level),
            std::cmp::Reverse(listing.member),
            listing.shop_item_id,
        )
    });
    let mut chosen = None;
    for listing in candidates {
        if applied.is_some_and(|applied| applied >= listing.level) {
            return Ok(true);
        }
        let query = ShopItemQuery::ShopItemId {
            shop_item_id: listing.shop_item_id,
        };
        if bridge::shops::can_enhance(loader, query.selector())? {
            chosen = Some(query);
            break;
        }
    }
    let Some(listing) = chosen else {
        return Ok(false);
    };
    if !wait_for_action(loader, GameAction::BuyItem).await? {
        return Ok(false);
    }
    let replies = Packets::<EnhanceItemPacket>::subscribe(&subscribe);
    if !bridge::shops::enhance(loader, listing.selector(), item.item_id)? {
        return Ok(false);
    }
    Ok(reply(&replies, |packet| {
        packet
            .item_ids
            .iter()
            .any(|id| id.as_f64() == Some(f64::from(item.item_id)))
            .then(|| {
                EnhancementKind {
                    pattern_id: packet.pattern_id.unwrap_or(0),
                    proc_id: packet.proc_id.unwrap_or(0),
                } == strategy.kind
            })
    })
    .await)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet, readiness, value},
    };

    struct Game {
        loaded: Option<i32>,
        shown: Option<i32>,
        replies: Vec<serde_json::Value>,
    }

    fn shop_id(args: &[Value]) -> i32 {
        let Value::Number(shop_id) = args[0] else {
            panic!("needs a shop id: {args:?}");
        };
        shop_id as i32
    }

    fn game(
        open: Option<i32>,
        replies: Vec<serde_json::Value>,
    ) -> (FakeLoader, Rc<Events>, Rc<RefCell<Game>>) {
        let events = Rc::new(Events::default());
        let state = Rc::new(RefCell::new(Game {
            loaded: open,
            shown: open,
            replies,
        }));
        let (publisher, game_state) = (events.clone(), state.clone());
        let loader = FakeLoader::new(move |callback, args| {
            let mut game = game_state.borrow_mut();
            let open = |game: &Game, wanted: i32| {
                game.shown.is_some() && (wanted <= 0 || game.loaded == Some(wanted))
            };
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" => Value::Bool(true),
                "shops.isOpen" => Value::Bool(open(&game, shop_id(args))),
                "shops.close" => {
                    let closed = open(&game, shop_id(args));
                    if closed {
                        game.shown = None;
                    }
                    Value::Bool(closed)
                }
                "shops.load" => {
                    game.loaded = Some(shop_id(args));
                    game.shown = game.shown.or(game.loaded);
                    Value::Null
                }
                "shops.getItem" => {
                    let Value::Object(selector) = &args[0] else {
                        panic!("getItem needs a selector: {args:?}");
                    };
                    match selector.get("shopItemId") {
                        Some(Value::Number(id)) if *id == 9740.0 => {
                            value(json!({ "shopItemId": 9740, "itemId": 11482 }))
                        }
                        _ => Value::Null,
                    }
                }
                "inventory.getItem" => {
                    value(json!({ "itemId": 5, "charItemId": 50, "name": "Gem", "quantity": 3 }))
                }
                "shops.buy" | "shops.sell" => {
                    for reply in std::mem::take(&mut game.replies) {
                        publisher.publish(&packet(reply));
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, events, state)
    }

    #[tokio::test(start_paused = true)]
    async fn loading_finishes_once_that_shop_is_open() {
        let (loader, events, _) = game(None, Vec::new());
        assert_eq!(
            load(&loader, |wants| events.subscribe(wants), 2114).await,
            Ok(true)
        );
        assert_eq!(loader.count("shops.load"), 1);

        let (loader, events, _) = game(Some(2114), Vec::new());
        assert_eq!(
            load(&loader, |wants| events.subscribe(wants), 2114).await,
            Ok(true)
        );
        assert_eq!(loader.count("shops.load"), 0);

        let (loader, events, _) = game(Some(2114), Vec::new());
        assert_eq!(
            load(&loader, |wants| events.subscribe(wants), 0).await,
            Ok(false)
        );
        assert_eq!(loader.count("shops.isOpen"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn loading_another_shop_replaces_the_one_on_screen() {
        let (loader, events, game) = game(Some(2114), Vec::new());
        assert_eq!(
            load(&loader, |wants| events.subscribe(wants), 211).await,
            Ok(true)
        );
        assert_eq!(game.borrow().shown, Some(211));
    }

    #[tokio::test(start_paused = true)]
    async fn loading_a_shop_that_never_opens_gives_up() {
        let loader = FakeLoader::new(|callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" => Value::Bool(true),
                "shops.isOpen" => Value::Bool(false),
                "shops.close" => Value::Bool(false),
                "shops.load" => Value::Null,
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let started = tokio::time::Instant::now();
        assert_eq!(
            load(&loader, |wants| events.subscribe(wants), 2114).await,
            Ok(false)
        );
        assert_eq!(started.elapsed(), LOAD_TIMEOUT);
        assert_eq!(loader.count("shops.isOpen"), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn loading_a_shop_ends_when_the_server_sends_it() {
        let open = Rc::new(std::cell::Cell::new(false));
        let state = open.clone();
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" => Value::Bool(true),
                "shops.isOpen" => Value::Bool(state.get()),
                "shops.close" => Value::Bool(false),
                "shops.load" => Value::Null,
                other => panic!("unexpected call {other}"),
            })
        });
        let events = Events::default();
        let started = tokio::time::Instant::now();
        let (loaded, ()) = tokio::join!(
            load(&loader, |wants| events.subscribe(wants), 2114),
            async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                events.publish(&packet(
                    json!({ "cmd": "loadShop", "shopinfo": {"ShopID": 99} }),
                ));
                tokio::time::sleep(Duration::from_millis(1_450)).await;
                open.set(true);
                events.publish(&packet(
                    json!({ "cmd": "loadShop", "shopinfo": {"ShopID": "2114"} }),
                ));
            }
        );
        assert_eq!(loaded, Ok(true));
        assert_eq!(started.elapsed(), Duration::from_millis(1_950));
        assert_eq!(loader.count("shops.isOpen"), 4);
        assert_eq!(loader.count("player.getReadiness"), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_popup_can_open_locally_just_after_the_shop_reply() {
        for delay in [0, 995] {
            let events = Rc::new(Events::default());
            let publisher = events.clone();
            let started = tokio::time::Instant::now();
            let reply = || packet(json!({"cmd":"loadShop", "shopinfo":{}}));
            let loader = FakeLoader::new(move |callback, _| {
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "world.isActionAvailable" => Value::Bool(true),
                    "shops.isOpen" => {
                        Value::Bool(started.elapsed() >= Duration::from_millis(delay + 20))
                    }
                    "shops.close" => Value::Bool(false),
                    "shops.load" => {
                        if delay == 0 {
                            publisher.publish(&reply());
                        }
                        Value::Null
                    }
                    other => panic!("unexpected call {other}"),
                })
            });
            let (opened, ()) = tokio::join!(
                load(&loader, |wants| events.subscribe(wants), 2114),
                async {
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        events.publish(&reply());
                    }
                }
            );
            assert_eq!(opened, Ok(true));
            assert_eq!(started.elapsed(), Duration::from_millis(delay) + POLL);
            assert_eq!(loader.count("shops.isOpen"), 4);
            assert_eq!(events.subscribers(), 0);
        }
    }

    fn by_shop_item(shop_item_id: i32) -> ShopItemQuery {
        ShopItemQuery::ShopItemId { shop_item_id }
    }

    #[tokio::test(start_paused = true)]
    async fn buying_reports_the_servers_answer_for_that_item() {
        let other = json!({ "cmd": "buyItem", "bitSuccess": 1, "ItemID": 9, "iQty": 1 });
        for (bought, expected) in [
            (
                json!({ "cmd": "buyItem", "bitSuccess": 1, "ItemID": 11482, "iQty": 1 }),
                true,
            ),
            (
                json!({ "cmd": "buyItem", "bitSuccess": 0, "ItemID": "11482" }),
                false,
            ),
            (
                json!({ "cmd": "buyItem", "bitSuccess": 0, "strMessage": "" }),
                false,
            ),
        ] {
            let (loader, events, _) = game(Some(2114), vec![other.clone(), bought.clone()]);
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                buy(&loader, subscribe, &by_shop_item(9740), 1).await,
                Ok(expected),
                "{bought}"
            );
        }

        let (loader, events, _) = game(Some(2114), vec![other]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            buy(&loader, subscribe, &by_shop_item(9740), 1).await,
            Ok(false)
        );

        let (loader, events, _) = game(Some(2114), Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            buy(&loader, subscribe, &by_shop_item(9740), 0).await,
            Ok(false)
        );
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            buy(&loader, subscribe, &by_shop_item(1), 1).await,
            Ok(false)
        );
        assert_eq!(loader.count("shops.buy"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn late_replies_settle_only_a_matching_purchase() {
        use mira_protocol::state::{GameState, quests::PurchaseReceipt};
        use tokio::time::Instant;

        struct Lite(FakeLoader, RefCell<GameState>);
        impl Loader for Lite {
            fn call(&self, name: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
                let result = self.0.call(name, args)?;
                if name == "shops.buy" {
                    self.1.borrow_mut().sent(
                        "%xt%zm%buyItem%42%11482%2114%9740%1%",
                        Instant::now().into_std(),
                    );
                }
                Ok(result)
            }
            fn moves(&self) -> &bridge::Moves {
                self.0.moves()
            }
            fn boost_uses(&self) -> &bridge::BoostUses {
                self.0.boost_uses()
            }
            fn purchase_receipt(&self) -> Option<PurchaseReceipt> {
                Some(self.1.borrow_mut().quests.watch_purchase())
            }
        }

        let (fake, events, _) = game(Some(2114), vec![]);
        let loader = Lite(fake, RefCell::default());
        loader
            .1
            .borrow_mut()
            .sent("%xt%zm%buyItem%42%9%2114%1%1%", Instant::now().into_std());
        tokio::time::advance(Duration::from_secs(5)).await;
        let purchase = by_shop_item(9740);
        let start = Instant::now();
        let (result, ()) = tokio::join!(
            buy(&loader, |wants| events.subscribe(wants), &purchase, 1),
            async {
                for reply in [
                    json!({"cmd":"buyItem","bitSuccess":1,"CharItemID":50,"iQty":1}),
                    json!({"cmd":"buyItem","bitSuccess":0,"ItemID":11482}),
                ] {
                    tokio::time::sleep(POLL).await;
                    loader
                        .1
                        .borrow_mut()
                        .apply("buyItem", &reply, Instant::now().into_std());
                    events.publish(&packet(reply));
                }
            }
        );
        assert_eq!(result, Ok(false));
        assert_eq!(start.elapsed(), POLL * 2);

        // A missing reply must not make all later identical purchases time out.
        let buy_once = || buy(&loader, |wants| events.subscribe(wants), &purchase, 1);
        assert_eq!(buy_once().await, Ok(false));
        let start = Instant::now();
        let (result, ()) = tokio::join!(buy_once(), async {
            tokio::time::sleep(POLL).await;
            let reply =
                json!({"cmd":"buyItem","bitSuccess":1,"ItemID":11482,"CharItemID":51,"iQty":1});
            loader
                .1
                .borrow_mut()
                .apply("buyItem", &reply, Instant::now().into_std());
            events.publish(&packet(reply));
        });
        assert_eq!(result, Ok(true));
        assert_eq!(start.elapsed(), POLL);
    }

    #[tokio::test(start_paused = true)]
    async fn selling_finishes_when_the_server_takes_that_stack() {
        let sold = |char_item_id: u32| json!({ "cmd": "sellItem", "CharItemID": char_item_id, "iQty": 1, "intAmount": 25 });
        let gem = ItemQuery::Name("Gem".into());
        let (loader, events, _) = game(None, vec![sold(51), sold(50)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(sell(&loader, subscribe, &gem, Some(1)).await, Ok(true));

        let (loader, events, _) = game(None, vec![sold(51)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(sell(&loader, subscribe, &gem, None).await, Ok(false));

        let (loader, events, _) = game(None, vec![sold(50)]);
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(sell(&loader, subscribe, &gem, Some(0)).await, Ok(false));
        assert_eq!(loader.count("shops.sell"), 0);
    }

    fn enhancer(
        level: f64,
        listings: Vec<serde_json::Value>,
        replies: Vec<serde_json::Value>,
    ) -> (FakeLoader, Rc<Events>, Rc<RefCell<Vec<Value>>>) {
        let events = Rc::new(Events::default());
        let applied = Rc::new(RefCell::new(Vec::new()));
        let (publisher, sent) = (events.clone(), applied.clone());
        let loader = FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" => Value::Bool(true),
                "shops.isOpen" => Value::Bool(shop_id(args) == 763),
                "inventory.getItem" => value(json!({
                    "itemId": 5, "slot": "Weapon", "enhId": 1, "enhLevel": level, "enhPatternId": 9
                })),
                "player.getLevel" => Value::Number(100.0),
                "player.isMember" => Value::Bool(false),
                "shops.canEnhance" => {
                    let Value::Object(selector) = &args[0] else {
                        panic!("canEnhance needs a selector: {args:?}");
                    };
                    Value::Bool(selector.get("shopItemId") != Some(&Value::Number(2.0)))
                }
                "shops.getShop" => value(json!({ "id": 763, "items": listings })),
                "shops.enhance" => {
                    assert_eq!(args[1], Value::Number(5.0));
                    sent.borrow_mut().push(args[0].clone());
                    for reply in &replies {
                        publisher.publish(&packet(reply.clone()));
                    }
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        (loader, events, applied)
    }

    fn enhancement_listing(
        shop_item_id: i32,
        slot: &str,
        pattern_id: i32,
        level: i32,
        member: bool,
    ) -> serde_json::Value {
        json!({
            "shopItemId": shop_item_id, "itemId": shop_item_id + 1000, "category": "Enhancement",
            "slot": slot, "patternId": pattern_id, "level": level, "member": member
        })
    }

    #[tokio::test(start_paused = true)]
    async fn enhancing_applies_the_best_listing_the_player_can_buy() {
        let listings = || {
            vec![
                enhancement_listing(1, "Weapon", 9, 100, true),
                enhancement_listing(2, "Weapon", 9, 95, false),
                enhancement_listing(3, "Weapon", 2, 100, false),
                enhancement_listing(4, "ar", 9, 100, false),
                enhancement_listing(6, "Weapon", 9, 80, false),
                enhancement_listing(5, "Weapon", 9, 90, false),
            ]
        };
        let lucky = |item_id: u32, pattern_id: u32| json!({ "cmd": "enhanceItemShop", "ItemIDs": [item_id], "EnhPID": pattern_id, "ProcID": 0, "EnhLvl": 90 });
        let sword = ItemQuery::Name("Sword".into());
        for (replies, expected) in [
            (vec![lucky(7, 9), lucky(5, 9)], true),
            (vec![lucky(5, 2)], false),
            (vec![lucky(7, 9)], false),
        ] {
            let (loader, events, applied) = enhancer(40.0, listings(), replies.clone());
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                enhance_item(&loader, subscribe, &sword, Rooms::default(), "Lucky", None).await,
                Ok(expected),
                "{replies:?}"
            );
            assert_eq!(*applied.borrow(), [by_shop_item(5).selector()]);
        }

        for level in [90.0, 100.0] {
            let (loader, events, applied) = enhancer(level, listings(), Vec::new());
            let subscribe = |wants| events.subscribe(wants);
            assert_eq!(
                enhance_item(&loader, subscribe, &sword, Rooms::default(), "lucky", None).await,
                Ok(true)
            );
            assert!(applied.borrow().is_empty());
        }

        let (loader, events, applied) = enhancer(40.0, listings(), Vec::new());
        let subscribe = |wants| events.subscribe(wants);
        assert_eq!(
            enhance_item(
                &loader,
                subscribe,
                &sword,
                Rooms::default(),
                "lucky",
                Some("dauntless")
            )
            .await,
            Ok(false)
        );
        assert!(applied.borrow().is_empty());
        assert_eq!(loader.count("shops.getShop"), 0);
    }

    #[test]
    fn merge_requirements_and_listing_ids_reach_scripts() {
        let shop = value(json!({
            "id": 2114, "name": "Alchemy Merge", "merge": true, "limited": false, "house": false,
            "items": [
                { "shopItemId": 9740, "itemId": 11482, "name": "Dragon Scale", "quantity": 2,
                  "maxStack": 1000, "cost": 0, "coins": false, "level": 0, "faction": null,
                  "requirements": [{ "itemId": 11475, "name": "Dragon Scape", "quantity": 1 }] },
                { "shopItemId": 4721, "itemId": 5588,
                  "faction": { "id": 20, "name": "Arcangrove", "rep": 302500 } },
                { "itemId": 1 }
            ]
        }));
        assert_eq!(
            serde_json::to_value(shop_from(shop).unwrap()).unwrap(),
            json!({ "id": 2114, "name": "Alchemy Merge", "merge": true, "limited": false,
                    "house": false, "items": [{
                        "shopItemId": 9740, "itemId": 11482, "name": "Dragon Scale",
                        "description": "", "category": "", "quantity": 2, "maxStack": 1000,
                        "cost": 0, "coins": false, "member": false, "level": 0, "faction": null,
                        "requirements": [{ "itemId": 11475, "name": "Dragon Scape", "quantity": 1 }]
                    }, {
                        "shopItemId": 4721, "itemId": 5588, "name": "", "description": "",
                        "category": "", "quantity": 1, "maxStack": 1, "cost": 0, "coins": false,
                        "member": false, "level": 0,
                        "faction": { "id": 20, "name": "Arcangrove", "rep": 302500 },
                        "requirements": []
                    }] })
        );
    }
}
