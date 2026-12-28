use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use mira_protocol::{EntityId, JsonMessage, MonMapId, QuestId, XmlMessage, XtMessage, packet};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::bank;
use super::quests::{Answer, Verdict};
use super::{
    BOOST_CHECK, Disconnect, JoinStage, JoinTarget, Load, Op, Phase, Recovery, Session, ShopStage,
    required_version,
};
use crate::aura::{self, Actor};
use crate::combat::{self, ITEM_SLOT};
use crate::enhancement::Enhanced;
use crate::event::{Event, NoticeKind, Place};
use crate::faction::{self, AddedFaction, Caught, Faction, FactionData};
use crate::inventory::{
    AddedItems, Inventory, Item, LoadInventory, Loadout, Picked, Removed, Sold, TurnIn, Worn,
};
use crate::player::{
    Balance, BoostUpdate, ClassChange, InitUserData, LevelUp, Me, Origin, Reward, SkillList,
    StatUpdate,
};
use crate::quest::{self, AchievementUpdate, QuestList, QuestUpdate};
use crate::room::{
    self, MonsterUpdate, MoveToArea, PeerData, PeerEntry, PlayerPatch, PlayerUpdate, Room, Tick,
};
use crate::shop::{Bought, LoadedShop};

const LOADOUT_SLOTS: [&str; 4] = ["Weapon", "he", "ba", "co"];

impl Session {
    pub(super) fn on_xml(&mut self, xml: &XmlMessage) {
        match xml.action.as_str() {
            "apiOK" if self.phase == Phase::Handshaking => {
                match packet::login(&self.username, &self.version, self.token.as_str()) {
                    Ok(login) => {
                        self.set_phase(Phase::LoggingIn);
                        self.send(&login);
                    }
                    Err(_) => self.close(Disconnect::Protocol(
                        "login field contains a protocol delimiter".into(),
                    )),
                }
            }
            "logout" => {
                let why = self.closing.take().unwrap_or(Disconnect::Ended);
                self.close(why);
            }
            "uER" => {
                if let Some(user) = &xml.user {
                    self.on_player_entered(user);
                }
            }
            "userGone" => {
                if let Some(user) = &xml.user {
                    self.on_player_left(user.id);
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_xt(&mut self, xt: &XtMessage) {
        let text = || xt.field(4).unwrap_or_default().to_owned();
        match xt.cmd() {
            "loginResponse" if self.phase == Phase::LoggingIn => self.on_login_response(xt),
            "server" => {
                let text = text();
                if text.to_ascii_lowercase().contains("invalid session") {
                    self.closing = Some(Disconnect::InvalidSession);
                }
                let joined = text.starts_with("You joined ");
                let goto_refused = text.to_ascii_lowercase().contains("goto")
                    && matches!(
                        self.current,
                        Some(Op::Join {
                            stage: JoinStage::Sent {
                                to: JoinTarget::Player(_),
                                ..
                            },
                            ..
                        })
                    );
                if goto_refused {
                    self.refusal = Some(text.clone());
                }
                self.emit(Event::Notice {
                    kind: NoticeKind::Server,
                    text,
                });
                if joined && let Some(room) = self.arriving.take() {
                    self.enter(room);
                }
            }
            "notify" => self.emit(Event::Notice {
                kind: NoticeKind::Notify,
                text: text(),
            }),
            "warning" => {
                let text = text();
                if matches!(
                    self.current,
                    Some(Op::Join {
                        stage: JoinStage::Sent { .. },
                        ..
                    })
                ) {
                    self.requested_spot = None;
                }
                self.combat.warned(&text, Instant::now());
                if combat::slow_down(&text) {
                    self.answer(Answer::SlowedDown);
                }
                self.refusal = Some(text.clone());
                self.emit(Event::Notice {
                    kind: NoticeKind::Warning,
                    text,
                });
            }
            "chatm" => {
                let raw = text();
                let (channel, text) = raw.split_once('~').unwrap_or(("", &raw));
                self.emit(Event::Chat {
                    channel: channel.to_owned(),
                    sender: xt.field(5).unwrap_or_default().to_owned(),
                    text: text.to_owned(),
                });
            }
            "whisper" => self.emit(Event::Whisper {
                sender: xt.field(5).unwrap_or_default().to_owned(),
                text: text(),
            }),
            "multiLoginWarning" => self.closing = Some(Disconnect::LoggedInElsewhere),
            "logoutWarning" => {
                let secs = xt.field(5).and_then(|secs| secs.parse().ok()).unwrap_or(0);
                self.closing = Some(Disconnect::Kicked { secs });
            }
            "zm" if xt.field(3) == Some("tryQuestComplete") => {
                if let Some(id) = xt.field(5).and_then(|id| id.parse().ok()) {
                    self.answer(Answer::TurnInEchoed(QuestId(id)));
                }
            }
            "exitArea" => {
                if let Some(eid) = xt.field(4).and_then(|eid| eid.parse().ok()) {
                    self.on_player_left(EntityId(eid));
                }
            }
            "uotls" => {
                if let (Some(name), Some(fields)) = (xt.field(4), xt.field(5)) {
                    self.apply_player_patch(name, PlayerPatch::from_xt(fields));
                }
            }
            "mtcid" => {
                if let Some(id) = xt.field(4).and_then(|id| id.parse().ok()) {
                    self.follow_door(id);
                }
            }
            "respawnMon" => {
                for id in text().split(',').filter_map(|id| id.trim().parse().ok()) {
                    let id = MonMapId(id);
                    if let Some(room) = self.room_mut() {
                        room.respawn_monster(id);
                    }
                    self.aggro_respawned(id);
                }
            }
            "resTimed" => {
                let to = match (xt.field(4), xt.field(5)) {
                    (Some(cell), Some(pad)) if !cell.is_empty() && !pad.is_empty() => {
                        Some((cell.to_owned(), pad.to_owned()))
                    }
                    _ => self.room.as_ref().map(|room| room.spawn_point.clone()),
                };
                if let Some((cell, pad)) = to {
                    let _ = self.move_to_cell(&cell, &pad);
                }
            }
            _ => {}
        }
    }

    fn follow_door(&mut self, id: i64) {
        let Some((cell, pad)) = self.room.as_ref().and_then(|room| {
            let map = self.loaded_map()?;
            let cell = map.cell(&room.cell)?;
            let door = cell.doors.iter().find(|door| door.id == id)?;
            (!room.locked(&door.cell)).then(|| (door.cell.clone(), door.pad.clone()))
        }) else {
            return;
        };
        if self.move_to_cell_with(&cell, &pad, true).is_ok() {
            self.fetch_cellmates();
            self.aggro_cell();
        }
    }

    pub(super) fn on_login_response(&mut self, xt: &XtMessage) {
        let accepted = xt.field(4) == Some("true");
        match xt.field(5).and_then(|eid| eid.parse().ok()) {
            Some(eid) if accepted => {
                self.me = Some(EntityId(eid));
                self.character = Some(Arc::new(Me {
                    id: EntityId(eid),
                    name: self.username.clone(),
                    ..Me::default()
                }));
                self.set_phase(Phase::Loading {
                    step: Load::Joining,
                });
                self.send(&packet::first_join());
                self.send(&packet::clear_ignore_list());
            }
            _ => {
                let message = xt.field(7).unwrap_or_default();
                let why = match required_version(message) {
                    Some(version) => Disconnect::ClientVersion(version),
                    None if message.ends_with("Access will be restored shortly.") => {
                        Disconnect::LockedOut(message.to_owned())
                    }
                    None => Disconnect::Rejected(message.to_owned()),
                };
                self.close(why);
            }
        }
    }

    pub(super) fn on_json(&mut self, json: JsonMessage, origin: Origin) -> Result<(), String> {
        fn read<T: DeserializeOwned>(json: &JsonMessage) -> Result<T, String> {
            T::deserialize(&json.data).map_err(|e| format!("{}: {e}", json.cmd))
        }
        if let Some(Value::Object(procs)) = json.data.get("procs") {
            let named = procs.iter().filter_map(|(id, proc)| {
                Some((id.parse().ok()?, proc.get("nam")?.as_str()?.to_owned()))
            });
            Arc::make_mut(&mut self.procs).extend(named);
        }
        match json.cmd.as_str() {
            "pa" | "pr" | "pp" | "pc" => {
                let event = read(&json)?;
                if let Some(me) = self.me_mut() {
                    let name = me.name.clone();
                    me.party.apply(event, &name);
                }
            }
            "moveToArea" => {
                let area: MoveToArea = read(&json)?;
                let requested = self.requested_spot.take_if(|spot| area.is_for(&spot.map));
                let (room, mine) = Room::arriving(area, self.me, requested);
                if let Some(mine) = &mine {
                    self.patch_me(&mine.vitals);
                }
                if let Some(mine) = mine {
                    let away_changed = self
                        .me_mut()
                        .map(|character| {
                            character.name = mine.name;
                            let changed = character.away != mine.away;
                            character.away = mine.away;
                            changed
                        })
                        .unwrap_or(false);
                    if away_changed {
                        self.emit(Event::AwayChanged { away: mine.away });
                    }
                }
                self.arriving = Some(room);
            }
            "initUserData" => {
                let entry: PeerEntry = read(&json)?;
                if Some(entry.uid) != self.me {
                    self.learn_player(&entry);
                    return Ok(());
                }
                if self.phase
                    != (Phase::Loading {
                        step: Load::Character,
                    })
                {
                    return Ok(());
                }
                let user: InitUserData = read(&json)?;
                let (Some(me), Some(area)) = (self.me, self.room.as_ref().map(|room| room.area))
                else {
                    return Ok(());
                };
                if user.uid == me {
                    if let Some(character) = self.me_mut() {
                        character.load(&user.data, Instant::now());
                    }
                    self.set_phase(Phase::Loading {
                        step: Load::Inventory,
                    });
                    self.send(&packet::retrieve_inventory(area, me));
                }
            }
            "initUserDatas" => {
                for entry in read::<PeerData>(&json)?.data {
                    self.learn_player(&entry);
                }
            }
            "balance" => {
                let balance: Balance = read(&json)?;
                if let Some(character) = self.me_mut() {
                    character.balance(balance);
                }
            }
            "xpboost" | "gboost" | "repboost" | "cpboost" => {
                let update: BoostUpdate = read(&json)?;
                if let Some(character) = self.me_mut() {
                    character.boosts.apply(&json.cmd, &update, Instant::now());
                }
            }
            "mtls" => {
                let update: MonsterUpdate = read(&json)?;
                self.patch_monster(update.id, &update.o);
            }
            "ct" | "cb" => {
                let tick = read::<Tick>(&json)?.into_decoded();
                let now = Instant::now();
                for (id, patch) in &tick.monsters {
                    if let Ok(id) = id.parse() {
                        self.patch_monster(MonMapId(id), patch);
                    }
                }
                for (name, patch) in &tick.players {
                    self.patch_player(name, patch);
                }
                for change in &tick.auras {
                    self.apply_aura(change, now);
                }
                for result in &tick.results {
                    self.settle(result, now);
                }
                for anim in &tick.anims {
                    if room::counter_warning(&anim.msg)
                        && let Some(Actor::Monster(id)) = aura::target(&anim.caster)
                        && let Some(monster) =
                            self.active_room_mut().and_then(|r| r.monster_mut(id))
                    {
                        let was = monster.countering(now);
                        let cast_time = tick
                            .cast_times
                            .iter()
                            .find(|(mid, _)| *mid == id)
                            .map(|&(_, ct)| ct);
                        match cast_time {
                            Some(ct) => monster.warn_counter_with_cast(ct, now),
                            None => monster.warn_counter(now),
                        }
                        if !was && monster.countering(now) {
                            self.emit(Event::CounterStarted { monster: id });
                        }
                    }
                }
                for &(id, cast_time) in &tick.cast_times {
                    if let Some(monster) = self.active_room_mut().and_then(|r| r.monster_mut(id)) {
                        monster.extend_counter(cast_time, now);
                    }
                }
            }
            "sars" => self.settle(&read(&json)?, Instant::now()),
            "aura+" | "aura++" | "aura+p" | "aura=" | "aura-" | "aura--" => {
                self.apply_aura(&read(&json)?, Instant::now());
            }
            "clearAuras" => {
                let now = Instant::now();
                let woke = if let Some(character) = self.me_mut() {
                    let was_disabled = combat::disabled(character, now);
                    character.auras.clear_unless_persistent();
                    was_disabled && !combat::disabled(character, now)
                } else {
                    false
                };
                if woke {
                    self.combat.wake_auto(now);
                }
            }
            "uotls" => {
                let update: PlayerUpdate = read(&json)?;
                self.apply_player_patch(&update.name, update.o);
            }
            "event" => {
                let zone = json.data.pointer("/args/zoneSet").and_then(Value::as_str);
                if let Some(zone) = zone {
                    let zone = (!zone.is_empty()).then(|| zone.to_owned());
                    if self.room.as_ref().is_some_and(|room| room.zone != zone)
                        && let Some(room) = self.room_mut()
                    {
                        room.zone = zone.clone();
                        self.emit(Event::Zone { zone });
                    }
                }
            }
            "stu" => {
                let update: StatUpdate = read(&json)?;
                if let Some(character) = self.me_mut() {
                    character.apply_stats(update);
                }
            }
            "seia" => self.on_slot_filled(read(&json)?, Instant::now()),
            "sAct" => {
                let skills: SkillList = read(&json)?;
                let class_changed = std::mem::take(&mut self.class_changed);
                let restart = self.me_mut().map(|character| {
                    let kept_item = character.learn_skills(skills);
                    if class_changed {
                        character
                            .skills
                            .iter()
                            .map(|skill| skill.slot.clone())
                            .collect::<Vec<_>>()
                    } else if kept_item {
                        vec![ITEM_SLOT.to_owned()]
                    } else {
                        Vec::new()
                    }
                });
                for slot in restart.into_iter().flatten() {
                    self.combat.restart_clock(&slot);
                }
            }
            "loadInventoryBig"
                if self.phase
                    == (Phase::Loading {
                        step: Load::Inventory,
                    }) =>
            {
                let loaded: LoadInventory = read(&json)?;
                let Some(character) = self.me_mut() else {
                    return Ok(());
                };
                let (level, gold) = (character.level, character.gold);
                character.bank_count = loaded.bank_count;
                let mut items = self.parse_each("inventory item", loaded.items);
                items.extend(self.parse_each("house item", loaded.hitems));
                self.inventory.items = Arc::new(items);
                self.factions = self
                    .parse_each::<FactionData>("faction", loaded.factions)
                    .into_iter()
                    .map(Faction::from)
                    .collect();
                self.ready_once = true;
                self.ready_since = Some(Instant::now());
                self.reconnects = 0;
                self.boost_check = Some(Instant::now() + BOOST_CHECK);
                if let Some(Recovery { why, .. }) = self.recovery.take() {
                    self.epoch.fetch_add(1, Ordering::SeqCst);
                    self.stale = Some(why);
                }
                self.set_phase(Phase::Ready);
                self.emit(Event::Ready {
                    level,
                    gold,
                    items: self.inventory.items.len(),
                });
            }
            "addItems" => {
                for (key, item) in read::<AddedItems>(&json)?.items {
                    let event = if item.bank {
                        let added = self
                            .bank
                            .as_mut()
                            .and_then(|bank| Inventory::add_bank(bank, key, item));
                        if let Some(added) = added {
                            if added.new_stack {
                                self.stored(added.coins, 1);
                            }
                            Some(added.event)
                        } else {
                            None
                        }
                    } else {
                        self.inventory.add(key, item)
                    };
                    if let Some(event) = event {
                        if let Event::ItemChanged { id, qty, place, .. } = event {
                            self.emit(Event::ItemReceived { id, qty, place });
                        }
                        self.emit(event);
                    }
                }
            }
            "dropItem" => {
                for (key, item) in read::<AddedItems>(&json)?.items {
                    if let Some(event) = self.inventory.offer(key, item) {
                        self.emit(event);
                    }
                }
            }
            "getDrop" => {
                let picked: Picked = read(&json)?;
                let (id, ok, bank) = (picked.id, picked.ok, picked.bank);
                if let Some(added) = self.inventory.pick(picked, self.bank.as_mut()) {
                    if bank && added.new_stack {
                        self.stored(added.coins, 1);
                    }
                    self.emit(added.event);
                    if bank {
                        self.emit(Event::ItemReceived {
                            id,
                            qty: added.qty,
                            place: Place::Bank,
                        });
                    }
                }
                if ok {
                    self.emit(Event::ItemPickedUp { id });
                }
                self.picked(id, ok);
            }
            "turnIn" => {
                for event in self.inventory.turn_in(&read::<TurnIn>(&json)?) {
                    self.emit(event);
                }
            }
            "sellItem" => {
                let sold: Sold = read(&json)?;
                if sold.ok {
                    let remaining = self.inventory.sell(&sold);
                    let qty_now = match &remaining {
                        Some(Event::ItemChanged { qty, .. }) => *qty,
                        _ => 0,
                    };
                    if let Some(event) = remaining {
                        self.emit(event);
                    }
                    if let Some(character) = self.me_mut() {
                        character.receive(sold.amount, sold.coins);
                    }
                    self.emit(Event::ItemSold {
                        char_item_id: sold.char_item_id,
                        qty: sold.qty,
                        qty_now,
                        amount: sold.amount,
                        coins: sold.coins,
                    });
                }
                self.on_sold(sold.char_item_id, sold.ok);
            }
            "removeItem" => {
                if let Some(event) = self.inventory.remove(&read::<Removed>(&json)?) {
                    self.emit(event);
                }
            }
            "buyItem" => self.on_bought(read::<Bought>(&json)?),
            "enhanceItemShop" | "enhanceItemLocal" => {
                let enhanced: Enhanced = read(&json)?;
                if self.inventory.apply_enhancement(&enhanced)
                    && let Some(character) = self.me_mut()
                {
                    character.spend(enhanced.cost, enhanced.coins);
                }
            }
            "loadBank" => {
                let loaded: bank::Loaded = read(&json)?;
                if loaded.ok {
                    let items = self.parse_each::<Item>("bank item", loaded.items);
                    let bank = self.bank.get_or_insert_with(|| Arc::new(Vec::new()));
                    let bank = Arc::make_mut(bank);
                    for item in items {
                        if let Some(held) = bank.iter_mut().find(|held| held.id == item.id) {
                            *held = item;
                        } else {
                            bank.push(item);
                        }
                    }
                    self.emit(Event::BankLoaded);
                }
            }
            "bankFromInv" => self.on_moved(read::<bank::Deposited>(&json)?.into()),
            "bankToInv" => self.on_moved(read::<bank::Withdrew>(&json)?.into()),
            "bankSwapInv" => self.on_moved(read::<bank::Swapped>(&json)?.into()),
            "equipItem" | "unequipItem" => {
                let worn: Worn = read(&json)?;
                if Some(worn.uid) == self.me {
                    let on = json.cmd == "equipItem";
                    if on && self.inventory.items.iter().any(|i| i.id == worn.id) {
                        self.clear_afk();
                    }
                    self.inventory.wear(worn.id, on);
                    self.on_worn(worn.id, on);
                }
            }
            "wearItem" | "unwearItem" => {
                let worn: Worn = read(&json)?;
                if Some(worn.uid) == self.me && worn.ok {
                    self.inventory.set_worn(worn.id, json.cmd == "wearItem");
                }
            }
            "wearLoadout" => {
                let loadout: Loadout = read(&json)?;
                if Some(loadout.uid) == self.me {
                    for slot in LOADOUT_SLOTS {
                        self.inventory.unwear_slot(slot);
                        if let Some(piece) = loadout.costume.get(slot) {
                            self.inventory.set_worn(piece.id, true);
                        }
                    }
                }
            }
            "addGoldExp" => {
                let reward: Reward = read(&json)?;
                if let Some(points) = self.me_mut().and_then(|c| c.gain(&reward)) {
                    self.inventory.set_class_points(points);
                }
                if let Some(id) = reward.faction {
                    faction::add_rep(&mut self.factions, id, reward.rep);
                }
                if let (Some(id), "m") = (reward.id, reward.source.as_str()) {
                    let name = self
                        .arriving
                        .as_ref()
                        .or(self.room.as_deref())
                        .and_then(|room| room.monsters.iter().find(|m| m.id == id))
                        .map(|m| m.name.clone())
                        .unwrap_or_default();
                    self.emit(Event::Killed {
                        id,
                        name,
                        gold: reward.gold,
                        exp: reward.exp,
                    });
                }
            }
            "CatchResult" => {
                let caught: Caught = read(&json)?;
                faction::add_rep(&mut self.factions, faction::FISHING, caught.result.rep);
            }
            "levelUp" => {
                let level: LevelUp = read(&json)?;
                if let Some(level) = self
                    .me_mut()
                    .and_then(|character| character.level_up(&level, origin))
                {
                    self.emit(Event::LeveledUp { level });
                }
            }
            "updateClass" => {
                let class: ClassChange = read(&json)?;
                if Some(class.uid) == self.me {
                    self.class_changed = true;
                    if let Some(character) = self.me_mut() {
                        character.change_class(&class);
                    }
                } else if let Some(player) = self.room_mut().and_then(|r| r.player_by_id(class.uid))
                {
                    player.class_name = class.class_name;
                }
            }
            "addFaction" => {
                let added: AddedFaction = read(&json)?;
                faction::learn(&mut self.factions, added.faction.into());
            }
            "updateQuest" => {
                let update: QuestUpdate = read(&json)?;
                if let Some(character) = self.me_mut() {
                    character.quests.update(&update);
                }
            }
            "setAchievement" => {
                let update: AchievementUpdate = read(&json)?;
                if let Some(character) = self.me_mut() {
                    character.quests.set_achievement(&update);
                }
            }
            "getQuests" => {
                let list: QuestList = read(&json)?;
                let ids = list.ids();
                for error in quest::learn(&mut self.quests, list) {
                    self.emit(Event::Unreadable {
                        error,
                        packet: None,
                    });
                }
                self.answer(Answer::Quests(ids));
            }
            "loadShop" => {
                let shop = Arc::new(read::<LoadedShop>(&json)?.shopinfo);
                let id = shop.id;
                self.shop_maps.insert(id, shop.maps.clone());
                self.shop = Some(shop);
                if matches!(self.current, Some(Op::Shop { id: wanted, stage: ShopStage::Sent { .. }, .. }) if wanted == id)
                    && let Some(Op::Shop { reply, .. }) = self.current.take()
                {
                    self.replies.push((reply, Ok(())));
                }
            }
            "acceptQuest" => {
                let verdict: Verdict = read(&json)?;
                if verdict.ok && self.accepted_quests.insert(verdict.id) {
                    self.emit(Event::QuestAccepted { id: verdict.id });
                }
                self.answer(Answer::Accepted(verdict));
            }
            "ccqr" => {
                let verdict: Verdict = read(&json)?;
                if verdict.ok {
                    self.accepted_quests.remove(&verdict.id);
                    self.emit(Event::QuestCompleted { id: verdict.id });
                }
                self.answer(Answer::TurnedIn(verdict));
            }
            _ => {}
        }
        Ok(())
    }
}
