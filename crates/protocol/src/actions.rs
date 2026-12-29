use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

use tokio::sync::{mpsc, oneshot};

use crate::{Action, Error, Item, MonMapId, Position, State, Update, World, wire};

const SLOTS: [&str; 6] = ["aa", "a1", "a2", "a3", "a4", "i1"];

pub(crate) enum Command {
    Write(String),
    Bank(u64, i32),
    Wake,
}

#[derive(Default, Clone, Copy)]
struct Cooldown {
    action: u8,
    until: Option<Instant>,
    previous: Option<Instant>,
}

pub struct Client {
    pub world: World,
    pub spawn: Option<(String, String)>,
    pub(crate) respawn: Option<Instant>,
    pub(crate) landing: Option<(String, String, String)>,
    pub(crate) door: Option<i32>,
    out: mpsc::Sender<Command>,
    stop: Option<oneshot::Sender<()>>,
    clock: [Cooldown; 6],
    check_purchase: Option<Instant>,
    global: Option<Instant>,
    next_id: u8,
    auto: bool,
}

impl Client {
    pub(crate) fn new(world: World, out: mpsc::Sender<Command>, stop: oneshot::Sender<()>) -> Self {
        Self {
            world,
            spawn: None,
            respawn: None,
            landing: None,
            door: None,
            out,
            stop: Some(stop),
            clock: Default::default(),
            check_purchase: None,
            global: None,
            next_id: 1,
            auto: false,
        }
    }

    pub fn disconnect(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    fn queue(&self, cmd: Command) -> Result<(), Error> {
        if self.stop.is_none() {
            return Err(Error::Closed);
        }
        self.out.try_send(cmd).map_err(|e| match e {
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
            mpsc::error::TrySendError::Full(_) => Error::Full,
        })
    }

    pub fn send(&self, packet: &str) -> Result<(), Error> {
        if packet.len() > wire::MAX_FRAME || packet.contains('\0') || !packet.starts_with("%xt%") {
            return Err(wire::Error::Xt.into());
        }
        self.queue(Command::Write(packet.to_owned()))
    }

    pub(crate) fn xt(&self, cmd: &str, room: i32, args: &[&str]) -> Result<(), Error> {
        self.queue(Command::Write(wire::xt(cmd, room, args)?))
    }

    pub fn room(&self, cmd: &str, args: &[&str]) -> Result<(), Error> {
        self.xt(cmd, self.world.room.id, args)
    }

    pub fn command(&self, args: &[&str]) -> Result<(), Error> {
        self.xt("cmd", 1, args)
    }

    pub fn join(&mut self, map: &str, cell: &str, pad: &str) -> Result<(), Error> {
        let user = &self.world.me.username;
        if cell.is_empty() {
            self.command(&["tfer", user, map])
        } else {
            self.room("cmd", &["tfer", user, map, cell, pad])
        }?;
        self.landing = (!cell.is_empty()).then(|| (map.into(), cell.into(), pad.into()));
        Ok(())
    }

    pub(crate) fn cellmates(&self) -> Result<(), Error> {
        let ids: Vec<_> = self
            .world
            .room
            .players
            .iter()
            .filter(|p| p.cell == self.world.me.cell && p.level == 0.)
            .map(|p| p.user_id.to_string())
            .collect();
        if !ids.is_empty() {
            self.room(
                "retrieveUserDatas",
                &ids.iter().map(String::as_str).collect::<Vec<_>>(),
            )?;
        }
        Ok(())
    }

    pub fn jump(&mut self, cell: &str, pad: &str) -> Result<(), Error> {
        if cell.is_empty() || self.world.room.locked(cell) {
            return Err(Error::Action);
        }
        self.room("moveToCell", &[cell, pad])?;
        self.door = None;
        self.world.place(cell, pad);
        self.auto = false;
        self.cellmates()
    }

    pub(crate) fn follow_door(&mut self, id: i32) -> Result<(), Error> {
        let Some(map) = self.world.room.map.as_ref() else {
            self.door = Some(id);
            return Ok(());
        };
        if let Some(d) = map
            .cell(&self.world.me.cell)
            .and_then(|c| c.doors.iter().find(|d| d.id == id))
            && !self.world.room.locked(&d.cell)
        {
            let (cell, pad) = (d.cell.clone(), d.pad.clone());
            self.world.place(&cell, &pad);
            self.auto = false;
            self.cellmates()?;
        }
        Ok(())
    }

    pub fn walk(&mut self, x: i32, y: i32, speed: i32) -> Result<(), Error> {
        self.room("mv", &[&x.to_string(), &y.to_string(), &speed.to_string()])?;
        self.world.me.position = Some(Position {
            x: x.into(),
            y: y.into(),
        });
        Ok(())
    }

    pub fn rest(&self) -> Result<(), Error> {
        self.xt("restRequest", 1, &[""])
    }

    pub fn afk(&self, on: bool) -> Result<(), Error> {
        self.xt("afk", 1, &[if on { "true" } else { "false" }])
    }
    pub fn emote(&self, name: &str) -> Result<(), Error> {
        self.xt("emotea", 1, &[name])
    }

    pub fn quests(&self, ids: &[i32]) -> Result<(), Error> {
        if ids.is_empty() {
            return Err(Error::Action);
        }
        let ids: Vec<_> = ids.iter().map(i32::to_string).collect();
        self.room(
            "getQuests",
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }

    pub fn complete(&self, id: i32, reward: i32, special: bool, times: i32) -> Result<(), Error> {
        self.room(
            "tryQuestComplete",
            &[
                &id.to_string(),
                &reward.to_string(),
                if special { "true" } else { "false" },
                &times.to_string(),
                "wvz",
            ],
        )
    }

    pub fn use_item(&self, id: i32) -> Result<(), Error> {
        if self.world.inventory.quantity(id) == 0 {
            return Err(Error::Action);
        }
        self.xt("serverUseItem", -1, &["+", &id.to_string()])
    }

    pub fn slot_item(&mut self, id: i32) -> Result<(), Error> {
        let item = self
            .world
            .inventory
            .items
            .iter()
            .find(|i| i.item_id == id)
            .ok_or(Error::Action)?;
        let now = tokio::time::Instant::now().into_std();
        if self.world.slotting.is_some_and(|(_, _, until)| now < until) {
            return Err(Error::Action);
        }
        let action = item.consumable_action().ok_or(Error::Action)?;
        self.room("geia", &[&item.link, &item.meta, &id.to_string()])?;
        self.world.consumable = None;
        self.world.slotting = Some((id, action, now + Duration::from_secs(5)));
        Ok(())
    }

    pub fn equip(&self, id: i32, wear: bool, on: bool) -> Result<(), Error> {
        let item = self
            .world
            .inventory
            .items
            .iter()
            .chain(&self.world.inventory.house)
            .find(|i| i.item_id == id)
            .ok_or(Error::Action)?;
        if on
            && ((wear && !item.slot().is_costume())
                || (!wear && item.slot().needs_enhancement() && item.enhancement.is_none()))
        {
            return Err(Error::Action);
        }
        let verb = match (wear, on) {
            (false, true) => "equipItem",
            (false, false) => "unequipItem",
            (true, true) => "wearItem",
            (true, false) => return self.room("unwearItem", &[&item.slot]),
        };
        self.room(verb, &[&id.to_string()])
    }

    pub fn load_bank(&mut self) -> Result<(), Error> {
        let epoch = self.world.inventory.begin_bank_load();
        self.queue(Command::Bank(epoch, self.world.char_id))
    }

    pub fn bank(&self, deposit: Option<i32>, withdraw: Option<i32>) -> Result<(), Error> {
        let inv = &self.world.inventory;
        let owned = |i: &&Item| Some(i.item_id) == deposit;
        let from = inv.items.iter().chain(&inv.house).find(owned);
        let to = inv.bank.iter().find(|i| Some(i.item_id) == withdraw);
        if from.is_some() != deposit.is_some() || to.is_some() != withdraw.is_some() {
            return Err(Error::Action);
        }
        let char_id = |item: &Item| item.char_item_id.unwrap_or(0).to_string();
        match (from, to) {
            (Some(a), Some(b)) => self.room(
                "bankSwapInv",
                &[
                    &a.item_id.to_string(),
                    &char_id(a),
                    &b.item_id.to_string(),
                    &char_id(b),
                ],
            ),
            (Some(a), None) => self.room("bankFromInv", &[&a.item_id.to_string(), &char_id(a)]),
            (None, Some(b)) => self.room("bankToInv", &[&b.item_id.to_string(), &char_id(b)]),
            _ => Err(Error::Action),
        }
    }

    pub fn buy(&mut self, listing: i32, quantity: i32) -> Result<(), Error> {
        // A refusal may omit the item ID, so only one buy can await a receipt.
        if self.world.inventory.purchase.is_some() {
            return Err(Error::Action);
        }
        let shop = self.world.shop.as_ref().ok_or(Error::Action)?;
        let item = shop
            .items
            .iter()
            .find(|i| i.shop_item_id == listing)
            .ok_or(Error::Action)?;
        if !self.world.can_buy(item, quantity) {
            return Err(Error::Action);
        }
        let units = item.units(quantity).ok_or(Error::Action)?;
        self.room(
            "buyItem",
            &[
                &item.item_id.to_string(),
                &shop.id.to_string(),
                &listing.to_string(),
                &units.to_string(),
            ],
        )?;
        self.world.inventory.purchase = Some((item.clone(), units, shop.house));
        self.check_purchase = Some(tokio::time::Instant::now().into_std() + Duration::from_secs(5));
        Ok(())
    }

    pub fn sell(&self, id: i32, quantity: i32) -> Result<(), Error> {
        let inv = &self.world.inventory;
        let item = inv
            .items
            .iter()
            .chain(&inv.house)
            .find(|i| i.item_id == id && quantity > 0 && i.quantity >= quantity)
            .ok_or(Error::Action)?;
        self.room(
            "sellItem",
            &[
                &id.to_string(),
                &quantity.to_string(),
                &item.char_item_id.ok_or(Error::Action)?.to_string(),
            ],
        )
    }

    pub fn enhance(&self, target: i32, listing: i32) -> Result<(), Error> {
        let shop = self.world.shop.as_ref().ok_or(Error::Action)?;
        let item = shop
            .items
            .iter()
            .find(|i| i.shop_item_id == listing)
            .ok_or(Error::Action)?;
        if !self.world.can_enhance(item)
            || !self
                .world
                .inventory
                .items
                .iter()
                .any(|i| i.item_id == target && i.slot == item.slot)
        {
            return Err(Error::Action);
        }
        self.room(
            "enhanceItemShop",
            &[
                &target.to_string(),
                &item.item_id.to_string(),
                &shop.id.to_string(),
            ],
        )
    }

    pub fn skill(&self, index: usize) -> Option<&Action> {
        let reference = *SLOTS.get(index)?;
        self.world.skills.iter().find(|s| s.reference == reference)
    }

    pub fn global_remaining(&self, now: Instant) -> Duration {
        self.global
            .map_or(Duration::ZERO, |t| t.saturating_duration_since(now))
    }

    pub fn remaining(&self, index: usize, now: Instant) -> Duration {
        self.clock
            .get(index)
            .and_then(|c| {
                if index == 0 {
                    c.until
                } else {
                    c.until.max(self.global)
                }
            })
            .map_or(Duration::ZERO, |t| t.saturating_duration_since(now))
    }

    pub fn ready(&self, index: usize, now: Instant) -> bool {
        self.castable(index) && self.remaining(index, now).is_zero()
    }

    pub fn castable(&self, index: usize) -> bool {
        self.world.ready
            && self.world.me.state != Some(State::Dead)
            && self.skill(index).is_some_and(|s| {
                s.unlocked && f64::from(s.mana) * self.world.mana_rate <= self.world.me.mp
            })
            && (index != 5
                || self
                    .world
                    .consumable
                    .is_some_and(|id| self.world.inventory.quantity(id) > 0))
    }

    pub fn untarget(&mut self) {
        self.world.room.target = None;
        self.cancel_auto();
    }

    pub fn cancel_auto(&mut self) {
        self.auto = false;
    }

    pub fn attack(&mut self, id: MonMapId, now: Instant) -> Result<(), Error> {
        if !self.available(id) {
            return Err(Error::Action);
        }
        if self.remaining(0, now).is_zero() {
            self.cast(0, Some(id), false, now)?;
        } else if !self.auto || self.world.room.target.is_none() {
            // Retargeting during cooldown sends nothing, but arms a new deadline.
            self.queue(Command::Wake)?;
        }
        self.world.room.target = Some(id);
        self.auto = true;
        Ok(())
    }

    fn available(&self, id: MonMapId) -> bool {
        self.world
            .room
            .monster(id)
            .is_some_and(|m| m.available && m.cell == self.world.me.cell)
    }

    pub fn cast(
        &mut self,
        index: usize,
        target: Option<MonMapId>,
        force: bool,
        now: Instant,
    ) -> Result<u8, Error> {
        let skill = self.skill(index).ok_or(Error::Action)?;
        if !force && !self.ready(index, now) {
            return Err(Error::Action);
        }
        let mut aims = String::new();
        let room = &self.world.room;
        let me = &self.world.me;
        let reference = &skill.reference;
        let mut primary = None;
        if matches!(skill.target.as_str(), "s" | "f") {
            write!(aims, "{reference}>p:{}", me.user_id).unwrap();
            if skill.target == "f" {
                for p in room
                    .players
                    .iter()
                    .filter(|p| p.cell == me.cell && p.state != Some(State::Dead))
                    .take(skill.max_targets.saturating_sub(1))
                {
                    write!(aims, ",{reference}>p:{}", p.user_id).unwrap();
                }
            }
        } else {
            let id = target
                .or(room.target)
                .filter(|id| self.available(*id))
                .ok_or(Error::Action)?;
            primary = Some(id);
            write!(aims, "{reference}>m:{id}").unwrap();
            for m in room
                .monsters
                .iter()
                .filter(|m| m.mon_map_id != id && m.available && m.cell == me.cell)
                .take(skill.max_targets.saturating_sub(1))
            {
                write!(aims, ",{reference}>m:{}", m.mon_map_id).unwrap();
            }
        }
        let action = self.next_id;
        let act = action.to_string();
        if index == 5 {
            let id = self.world.consumable.ok_or(Error::Action)?;
            self.xt("gar", 1, &[&act, &aims, &id.to_string(), "wvz"])?;
        } else {
            self.xt("gar", 1, &[&act, &aims, "wvz"])?;
        }
        let scale = 1. - self.world.haste;
        let until = |ms: f64| now + Duration::from_millis((ms * scale).ceil() as u64);
        self.clock[index] = Cooldown {
            action,
            previous: self.clock[index].until,
            until: Some(until(f64::from(skill.cooldown))),
        };
        if index != 0 {
            self.global = Some(until(1500.));
        }
        self.next_id = action % 250 + 1;
        if primary.is_some() {
            self.world.room.target = primary;
        }
        Ok(action)
    }

    pub(crate) fn acknowledge(&mut self, update: &Update) {
        let me = self.world.me.user_id;
        for (index, clock) in self.clock.iter_mut().enumerate() {
            if clock.action == 0 {
                continue;
            }
            let id = i64::from(clock.action);
            let landed = match update {
                Update::Combat(tick) => tick.landed(id, me),
                Update::Result(r)
                    if r.action == Some(id) && crate::combat::caster(&r.caster) == Some(me) =>
                {
                    r.outcome.map(|n| n != 0)
                }
                _ => None,
            };
            if let Some(landed) = landed {
                clock.action = 0;
                if !landed && index != 0 {
                    clock.until = clock.previous;
                }
            }
        }
    }

    pub(crate) fn reset_class(&mut self) {
        self.clock[..5].fill(Cooldown::default());
        self.global = None;
        self.auto = false;
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        let attack = (self.auto && self.world.room.target.is_some())
            .then_some(self.clock[0].until)
            .flatten();
        self.world
            .boosts
            .iter()
            .copied()
            .flatten()
            .chain(attack)
            .chain(self.respawn)
            .chain(
                self.check_purchase
                    .filter(|_| self.world.inventory.purchase.is_some()),
            )
            .chain(self.world.aura_deadline())
            .min()
    }

    pub(crate) fn tick(&mut self, now: Instant) -> Result<(), Error> {
        self.world.expire_auras(now);
        if self.check_purchase.is_some_and(|t| t <= now) {
            self.check_purchase = None;
            // Let the server settle an unanswered purchase before reusing its slot.
            if self.world.inventory.purchase.is_some() {
                self.room("retrieveInventory", &[&self.world.me.user_id.to_string()])?;
            }
        }
        if self.respawn.is_some_and(|t| t <= now) {
            self.room("resPlayerTimed", &[&self.world.me.user_id.to_string()])?;
            self.respawn = None;
        }
        for (i, boost) in ["gboost", "xpboost", "repboost", "cpboost"]
            .into_iter()
            .enumerate()
        {
            if self.world.boosts[i].is_some_and(|t| t <= now) {
                self.xt("serverUseItem", -1, &["-", boost])?;
                self.world.boosts[i] = None;
            }
        }
        if self.auto
            && let Some(id) = self.world.room.target
            && self.remaining(0, now).is_zero()
        {
            if self.ready(0, now)
                && self.available(id)
                && self.skill(0).is_some_and(|s| s.cooldown > 0)
            {
                self.cast(0, Some(id), false, now)?;
            } else {
                self.auto = false;
            }
        }
        Ok(())
    }
}
