use std::task::Poll;
use std::time::{Duration, Instant};

use mira_protocol::{CharItemId, ItemId, ShopItemId, packet};

use super::{ActionError, Limit, Op, Session};
use crate::REPLY_TIMEOUT;
use crate::event::{Event, Place};
use crate::inventory::{Inventory, Pool};
use crate::shop::{Bought, PurchaseRefusal, ShopItem};

const PENDING_BUY_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING_BUYS: usize = 32;

pub(super) enum Trade {
    Buy { listing: ShopItemId, qty: u32 },
    Sell { item: ItemId, qty: u32 },
}

pub(super) enum TradeStage {
    Waiting {
        wake: Option<Instant>,
    },
    Bought {
        listed: Box<ShopItem>,
        sent: Instant,
        deadline: Instant,
    },
    Sold {
        char_item_id: CharItemId,
        deadline: Instant,
    },
}

impl TradeStage {
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self {
            TradeStage::Waiting { wake } => *wake,
            TradeStage::Bought { deadline, .. } | TradeStage::Sold { deadline, .. } => {
                Some(*deadline)
            }
        }
    }
}

impl Session {
    pub(super) fn step_trade(
        &mut self,
        trade: &Trade,
        stage: &mut TradeStage,
        now: Instant,
    ) -> Poll<Result<(), ActionError>> {
        if let Err(e) = self.ensure_ready() {
            return Poll::Ready(Err(e));
        }
        if let TradeStage::Bought { deadline, .. } | TradeStage::Sold { deadline, .. } = *stage {
            if now < deadline {
                return Poll::Pending;
            }
            if let TradeStage::Bought { listed, sent, .. } =
                std::mem::replace(stage, TradeStage::Waiting { wake: None })
            {
                self.record_pending_buy(sent, *listed, now);
            }
            return Poll::Ready(Err(ActionError::NoReply));
        }
        let prepared = match *trade {
            Trade::Buy { listing, qty } => self.prepare_buy(listing, qty),
            Trade::Sell { item, qty } => self.prepare_sell(item, qty),
        };
        let (limit, packet, sent) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => return Poll::Ready(Err(e)),
        };
        if let Some(until) = self.cooling(limit, now) {
            *stage = TradeStage::Waiting { wake: Some(until) };
            return Poll::Pending;
        }
        self.limits.used(limit, now);
        self.send(&packet);
        let deadline = now + REPLY_TIMEOUT;
        *stage = match sent {
            Sent::Buy(listed) => TradeStage::Bought {
                listed,
                sent: now,
                deadline,
            },
            Sent::Sell(char_item_id) => TradeStage::Sold {
                char_item_id,
                deadline,
            },
        };
        Poll::Pending
    }

    fn prepare_buy(
        &self,
        listing: ShopItemId,
        qty: u32,
    ) -> Result<(Limit, String, Sent), ActionError> {
        let unusable = |why: String| Err(ActionError::Unusable(why));
        let (Some(me), Some(room)) = (&self.character, &self.room) else {
            return Err(ActionError::NotReady);
        };
        let Some(shop) = &self.shop else {
            return unusable("load a shop first".into());
        };
        let Some(listed) = shop.items.iter().find(|i| i.listing == listing) else {
            return Err(ActionError::NoTarget(format!(
                "shop {} has no listing {listing}",
                shop.id
            )));
        };
        let name = &listed.info.name;
        let held = self.held();
        if let Some(refusal) = listed.refusal(shop, me, held, &self.factions, qty, &self.inventory)
        {
            let why = match refusal {
                PurchaseRefusal::ShopLocked => format!("{} is locked", shop.name),
                PurchaseRefusal::MembersOnly => format!("{name} is for members"),
                PurchaseRefusal::QuestLocked => format!("{name} needs more quest progress"),
                PurchaseRefusal::NeedsReputation => format!("{name} needs more reputation"),
                PurchaseRefusal::SoldOut => format!("{name} is sold out"),
                PurchaseRefusal::InsufficientQuantity => {
                    let most = listed.most_buyable(me, held);
                    if most == 0 {
                        format!(
                            "{name} can't be bought now: it costs more than you have, its stack is full, \
                             or a merge item is missing"
                        )
                    } else {
                        format!("{name} sells {} to {most} at a time now", listed.qty)
                    }
                }
                PurchaseRefusal::InventoryFull => {
                    let pool = match listed.pool() {
                        Pool::House => "house inventory",
                        Pool::Misc => "misc inventory",
                        _ => "inventory",
                    };
                    format!("the {pool} has no room for {name}")
                }
            };
            return unusable(why);
        }
        let most = listed.most_buyable(me, held);
        let fixed = most < 2 || (listed.info.coins && listed.info.details.cost > 0);
        let fits = if fixed {
            qty == listed.qty
        } else {
            (listed.qty..=most).contains(&qty)
        };
        if !fits {
            return unusable(if fixed {
                format!("{name} sells only as {}", listed.qty)
            } else {
                format!("{name} sells {} to {most} at a time now", listed.qty)
            });
        }
        let wire_qty = (qty != listed.qty).then_some(qty);
        let packet = packet::buy_item(room.area, listed.id, shop.id, listing, wire_qty);
        Ok((Limit::BuyItem, packet, Sent::Buy(Box::new(listed.clone()))))
    }

    fn prepare_sell(&self, item: ItemId, qty: u32) -> Result<(Limit, String, Sent), ActionError> {
        let Some(room) = &self.room else {
            return Err(ActionError::NotReady);
        };
        let Some(held) = self.inventory.items.iter().find(|i| i.id == item) else {
            return Err(ActionError::NoTarget(format!(
                "item {item} isn't in the inventory"
            )));
        };
        let decor = matches!(held.info.kind.as_str(), "Floor Item" | "Wall Item");
        if held.equipped && (!decor || held.qty <= 1) {
            return Err(ActionError::Unusable(format!(
                "{} is equipped",
                held.info.name
            )));
        }
        if held.info.meta.contains("NoSell") {
            return Err(ActionError::Unusable(format!(
                "{} can't be sold",
                held.info.name
            )));
        }
        let most = if held.info.slot == "ar" { 1 } else { held.qty };
        if !(1..=most).contains(&qty) {
            return Err(ActionError::Unusable(format!(
                "{} sells 1 to {most} at a time",
                held.info.name
            )));
        }
        let packet = packet::sell_item(room.area, item, qty, held.char_item_id);
        Ok((Limit::SellItem, packet, Sent::Sell(held.char_item_id)))
    }

    pub(super) fn buy_now(&mut self, listing: ShopItemId, qty: u32, now: Instant) -> bool {
        if self.ensure_ready().is_err() || self.cooling(Limit::BuyItem, now).is_some() {
            return false;
        }
        let (Some(room), Some(shop)) = (&self.room, &self.shop) else {
            return false;
        };
        let Some(listed) = shop.items.iter().find(|i| i.listing == listing).cloned() else {
            return false;
        };
        let wire_qty = (qty != listed.qty).then_some(qty);
        let packet = packet::buy_item(room.area, listed.id, shop.id, listing, wire_qty);
        self.limits.used(Limit::BuyItem, now);
        self.record_pending_buy(now, listed, now);
        self.send(&packet);
        true
    }

    fn record_pending_buy(&mut self, sent: Instant, listed: ShopItem, now: Instant) {
        self.prune_pending_buys(now);
        while self.pending_buys.len() >= MAX_PENDING_BUYS {
            self.pending_buys.pop_front();
        }
        self.pending_buys.push_back((sent, listed));
    }

    fn prune_pending_buys(&mut self, now: Instant) {
        while self
            .pending_buys
            .front()
            .is_some_and(|(sent, _)| now.saturating_duration_since(*sent) > PENDING_BUY_TTL)
        {
            self.pending_buys.pop_front();
        }
    }

    pub(super) fn on_bought(&mut self, bought: Bought) {
        if bought.ok
            && let Some(char_item_id) = bought.char_item_id
        {
            self.emit(Event::ItemBought { char_item_id });
        }
        let matches_current = matches!(
            &self.current,
            Some(Op::Trade { stage: TradeStage::Bought { listed, .. }, .. })
                if bought.id.is_none_or(|id| id == listed.id)
        );
        let (listed, reply) = if matches_current
            && let Some(Op::Trade {
                stage: TradeStage::Bought { listed, .. },
                reply,
                ..
            }) = self.current.take()
        {
            (Some(*listed), Some(reply))
        } else {
            self.prune_pending_buys(Instant::now());
            let listed = match bought.id {
                Some(id) => self
                    .pending_buys
                    .iter()
                    .position(|(_, item)| item.id == id)
                    .and_then(|at| self.pending_buys.remove(at).map(|(_, item)| item)),
                None if self.pending_buys.len() == 1 => {
                    self.pending_buys.pop_front().map(|(_, item)| item)
                }
                None => None,
            };
            (listed, None)
        };
        if bought.ok
            && let Some(listed) = &listed
        {
            if let Some(me) = self.me_mut() {
                me.spend(
                    listed
                        .info
                        .details
                        .cost
                        .saturating_mul(u64::from(bought.qty)),
                    listed.info.coins,
                );
            }
            if bought.bank {
                match self.bank.as_mut() {
                    Some(bank) => {
                        let new_stack = !bank.iter().any(|i| i.id == listed.id);
                        if let Some(event) = Inventory::buy(bank, listed, &bought, Place::Bank) {
                            if new_stack {
                                self.stored(listed.info.coins, 1);
                            }
                            self.emit(event);
                        }
                    }
                    None => {
                        self.stored(listed.info.coins, 1);
                        self.emit(Event::ItemChanged {
                            id: listed.id,
                            name: listed.info.name.clone(),
                            qty: bought.qty,
                            place: Place::Bank,
                        });
                    }
                }
            } else if let Some(event) =
                Inventory::buy(&mut self.inventory.items, listed, &bought, Place::Inventory)
            {
                self.emit(event);
            }
        }
        if let Some(reply) = reply {
            let result = if bought.ok {
                Ok(())
            } else {
                let why = bought.message.filter(|m| !m.is_empty());
                let name = listed
                    .as_ref()
                    .map_or("that item", |item| item.info.name.as_str());
                Err(ActionError::Refused(why.unwrap_or_else(|| {
                    format!("the shop wouldn't sell {name}")
                })))
            };
            self.replies.push((reply, result));
        }
    }

    pub(super) fn on_sold(&mut self, char_item_id: CharItemId, ok: bool) {
        let matches = matches!(
            &self.current,
            Some(Op::Trade { stage: TradeStage::Sold { char_item_id: sold, .. }, .. })
                if *sold == char_item_id
        );
        if matches && let Some(Op::Trade { reply, .. }) = self.current.take() {
            let result = if ok {
                Ok(())
            } else {
                Err(ActionError::Refused(
                    "the shop wouldn't buy that item".into(),
                ))
            };
            self.replies.push((reply, result));
        }
    }
}

enum Sent {
    Buy(Box<ShopItem>),
    Sell(CharItemId),
}
