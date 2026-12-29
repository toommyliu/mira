use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    CombatCooldown, State,
    auras::Aura,
    bank, enhancements,
    inventory::{self, Item, ItemCount, ItemQuery, TempItem},
    player, positive_id,
    quests::{self, Cadence, Quest, QuestStatus, RewardKind},
    ready,
    shops::{self, Shop, ShopItem, ShopItemQuery},
    world::{self, Drop, MonMapId, Monster, MonsterDropsPacket, MonsterQuery},
};
use crate::bridge::{
    self, BridgeError, Event, Loader, Packets, Subscription, Value,
    packets::{Format, wire},
};

const MAX_QUESTS: usize = 100;

const HOLDINGS: [&str; 12] = [
    "addItems",
    "forceAddItem",
    "removeItem",
    "sellItem",
    "buyItem",
    "getDrop",
    "bankFromInv",
    "bankToInv",
    "bankSwapInv",
    "turnIn",
    "loadInventoryBig",
    "loadBank",
];

pub(crate) type GrabReply<T> = async_channel::Sender<Result<T, BridgeError>>;

#[derive(Clone)]
pub(crate) enum GrabJob {
    Read {
        source: GrabSource,
        reply: GrabReply<Option<GrabSnapshot>>,
    },
    Drops {
        mon_map_id: MonMapId,
        reply: GrabReply<Option<GrabGroup>>,
    },
    Holdings {
        ids: Vec<i32>,
        reply: GrabReply<Holdings>,
    },
    Load {
        load: Load,
        reply: GrabReply<bool>,
    },
    Act {
        action: GrabAction,
        reply: GrabReply<bool>,
    },
    Raw {
        source: GrabSource,
        reply: GrabReply<Option<String>>,
    },
    Items {
        reply: GrabReply<Option<Vec<Item>>>,
    },
    Watch {
        source: GrabSource,
        changed: async_channel::Sender<()>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GrabSource {
    Shop,
    Quests,
    Inventory,
    TempInventory,
    Bank,
    Monsters,
}

impl GrabSource {
    pub(crate) const ALL: [GrabSource; 6] = [
        GrabSource::Shop,
        GrabSource::Quests,
        GrabSource::Inventory,
        GrabSource::TempInventory,
        GrabSource::Bank,
        GrabSource::Monsters,
    ];

    pub(crate) fn columns(self) -> [&'static str; 2] {
        match self {
            GrabSource::Shop => ["Price", "Item ID"],
            GrabSource::Quests => ["Status", "Quest ID"],
            GrabSource::Inventory | GrabSource::TempInventory | GrabSource::Bank => {
                ["Quantity", "Item ID"]
            }
            GrabSource::Monsters => ["Cell", "MonMapID"],
        }
    }

    fn game_path(self) -> Option<&'static str> {
        match self {
            GrabSource::Shop => Some("world.shopinfo"),
            GrabSource::Quests => Some("world.questTree"),
            GrabSource::Inventory => Some("world.myAvatar.items"),
            GrabSource::TempInventory => Some("world.myAvatar.tempitems"),
            GrabSource::Bank => Some("world.bankinfo.BankArray"),
            GrabSource::Monsters => None,
        }
    }

    fn changed_by(self) -> fn(&Event) -> bool {
        match self {
            GrabSource::Shop => |event| changes(event, &["loadShop"]),
            GrabSource::Quests => |event| {
                changes(
                    event,
                    &[
                        "getQuests",
                        "getQuests2",
                        "getQuest",
                        "acceptQuest",
                        "updateQuest",
                        "ccqr",
                    ],
                )
            },
            GrabSource::Inventory => |event| {
                changes(
                    event,
                    &[
                        "equipItem",
                        "unequipItem",
                        "wearLoadout",
                        "enhanceItemShop",
                        "enhanceItemLocal",
                        "updateClass",
                    ],
                )
            },
            GrabSource::TempInventory => |event| changes(event, &["ccqr"]),
            GrabSource::Bank => |event| changes(event, &[]),
            GrabSource::Monsters => |event| changes(event, &["ccqr"]),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            GrabSource::Shop => "Shop",
            GrabSource::Quests => "Quests",
            GrabSource::Inventory => "Inventory",
            GrabSource::TempInventory => "Temp inventory",
            GrabSource::Bank => "Bank",
            GrabSource::Monsters => "Monsters",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Load {
    Shop(i32),
    Quests(Vec<i32>),
    HairShop(i32),
    ArmorCustomizer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadKind {
    Shop,
    Quests,
    HairShop,
    ArmorCustomizer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadProblem {
    Empty,
    NotAnId,
    TooMany,
}

impl LoadProblem {
    pub(crate) fn message(self) -> &'static str {
        match self {
            LoadProblem::Empty => "Type an ID",
            LoadProblem::NotAnId => "IDs are whole numbers above 0",
            LoadProblem::TooMany => "Load up to 100 quests at a time",
        }
    }
}

impl LoadKind {
    pub(crate) fn placeholder(self) -> &'static str {
        match self {
            LoadKind::Shop | LoadKind::HairShop => "Shop ID",
            LoadKind::Quests => "4567, 4570-4575",
            LoadKind::ArmorCustomizer => "",
        }
    }

    pub(crate) fn takes_ids(self) -> bool {
        self != LoadKind::ArmorCustomizer
    }

    pub(crate) fn parse(self, text: &str) -> Result<Load, LoadProblem> {
        let single = || match text.trim() {
            "" => Err(LoadProblem::Empty),
            id => positive_id(id).ok_or(LoadProblem::NotAnId),
        };
        Ok(match self {
            LoadKind::Shop => Load::Shop(single()?),
            LoadKind::HairShop => Load::HairShop(single()?),
            LoadKind::Quests => Load::Quests(quest_ids(text)?),
            LoadKind::ArmorCustomizer => Load::ArmorCustomizer,
        })
    }
}

fn quest_ids(text: &str) -> Result<Vec<i32>, LoadProblem> {
    let mut ids = Vec::new();
    for part in text
        .split([',', ' '])
        .filter(|part| !part.trim().is_empty())
    {
        let (first, last) = match part.split_once('-') {
            Some((first, last)) => (first, last),
            None => (part, part),
        };
        let (Some(first), Some(last)) = (positive_id(first), positive_id(last)) else {
            return Err(LoadProblem::NotAnId);
        };
        let (first, last) = (first.min(last), first.max(last));
        if last - first >= MAX_QUESTS as i32 {
            return Err(LoadProblem::TooMany);
        }
        for id in first..=last {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if ids.len() > MAX_QUESTS {
            return Err(LoadProblem::TooMany);
        }
    }
    if ids.is_empty() {
        return Err(LoadProblem::Empty);
    }
    Ok(ids)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GrabAction {
    Buy { shop_item_id: i32 },
    Accept { quest_id: i32 },
    FakeComplete { quest_id: i32 },
    Equip { item_id: i32 },
    Deposit { item_id: i32 },
    Withdraw { item_id: i32 },
    Jump { cell: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Act {
    Game(GrabAction),
    Register { quest_id: i32 },
    RegisterDrop { item_id: i32, name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Offer {
    pub(crate) act: Act,
    pub(crate) enabled: bool,
}

impl From<Act> for Offer {
    fn from(act: Act) -> Self {
        Self { act, enabled: true }
    }
}

impl Act {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Act::Game(GrabAction::Buy { .. }) => "Buy",
            Act::Game(GrabAction::Accept { .. }) => "Accept",
            Act::Game(GrabAction::FakeComplete { .. }) => "Fake complete",
            Act::Game(GrabAction::Equip { .. }) => "Equip",
            Act::Game(GrabAction::Deposit { .. }) => "To bank",
            Act::Game(GrabAction::Withdraw { .. }) => "To inventory",
            Act::Game(GrabAction::Jump { .. }) => "Jump to",
            Act::Register { .. } => "Register quest",
            Act::RegisterDrop { .. } => "Register drop",
        }
    }
}

impl GrabAction {
    pub(crate) fn failed(&self) -> &'static str {
        match self {
            GrabAction::Buy { .. } => "Couldn't buy it",
            GrabAction::Accept { .. } => "Couldn't accept it",
            GrabAction::FakeComplete { .. } => "Couldn't mark it done",
            GrabAction::Equip { .. } => "Couldn't equip it",
            GrabAction::Deposit { .. } => "Couldn't move it to the bank",
            GrabAction::Withdraw { .. } => "Couldn't move it to the inventory",
            GrabAction::Jump { .. } => "Couldn't jump there",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Holding {
    pub(crate) total: i32,
    pub(crate) bank: i32,
    pub(crate) rank: Option<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GrabLine {
    pub(crate) item_id: Option<i32>,
    pub(crate) name: String,
    pub(crate) quantity: i32,
    pub(crate) chance: Option<f64>,
    pub(crate) needed: bool,
    pub(crate) held: Holding,
    pub(crate) max_stack: Option<i32>,
    pub(crate) varies: bool,
    pub(crate) facts: Vec<(&'static str, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GrabGroup {
    pub(crate) title: &'static str,
    pub(crate) lines: Vec<GrabLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub(crate) key: i64,
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) meta: String,
    pub(crate) badges: Vec<&'static str>,
    pub(crate) facts: Vec<(&'static str, String)>,
    pub(crate) groups: Vec<GrabGroup>,
    pub(crate) acts: Vec<Offer>,
    pub(crate) drops_from: Option<MonMapId>,
    pub(crate) json: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Heading {
    pub(crate) name: String,
    pub(crate) facts: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GrabSnapshot {
    pub(crate) heading: Option<Heading>,
    pub(crate) map: Option<String>,
    pub(crate) entries: Vec<Entry>,
}

pub(crate) async fn run(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    cooldown: &CombatCooldown,
    job: GrabJob,
) {
    match job {
        GrabJob::Read { source, reply } => {
            let _ = reply.try_send(read(loader, source).await);
        }
        GrabJob::Drops { mon_map_id, reply } => {
            let _ = reply.try_send(drops(loader, &subscribe, mon_map_id).await);
        }
        GrabJob::Holdings { ids, reply } => {
            let _ = reply.try_send(holdings(loader, ids.into_iter()));
        }
        GrabJob::Load { load, reply } => {
            let _ = reply.try_send(run_load(loader, subscribe, load).await);
        }
        GrabJob::Act { action, reply } => {
            let _ = reply.try_send(act(loader, subscribe, cooldown, action).await);
        }
        GrabJob::Raw { source, reply } => {
            let _ = reply.try_send(raw(loader, source));
        }
        GrabJob::Items { reply } => {
            let _ = reply.try_send(items(loader));
        }
        GrabJob::Watch { source, changed } => watch(&subscribe, source, &changed).await,
    }
}

fn changes(event: &Event, also: &[&str]) -> bool {
    let Event::ExtensionResponse { packet } = event else {
        return false;
    };
    HOLDINGS
        .iter()
        .chain(also)
        .any(|cmd| packet.matches(Format::Json, cmd))
}

async fn watch(
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    source: GrabSource,
    changed: &async_channel::Sender<()>,
) {
    let events = subscribe(source.changed_by());
    loop {
        tokio::select! {
            biased;
            () = changed.closed() => return,
            _ = events.next() => {
                let _ = changed.try_send(());
            }
        }
    }
}

async fn run_load(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    load: Load,
) -> Result<bool, BridgeError> {
    match load {
        Load::Shop(shop_id) => shops::load(loader, subscribe, shop_id).await,
        Load::Quests(quest_ids) => Ok(quests::load_batch(loader, &quest_ids, false)
            .await?
            .contains(&true)),
        Load::HairShop(shop_id) => shops::load_hair_shop(loader, shop_id).await,
        Load::ArmorCustomizer => shops::open_armor_customizer(loader).await,
    }
}

async fn act(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    cooldown: &CombatCooldown,
    action: GrabAction,
) -> Result<bool, BridgeError> {
    match action {
        GrabAction::Buy { shop_item_id } => {
            shops::buy(
                loader,
                subscribe,
                &ShopItemQuery::ShopItemId { shop_item_id },
                1,
            )
            .await
        }
        GrabAction::Accept { quest_id } => quests::accept(loader, subscribe, quest_id, true).await,
        GrabAction::FakeComplete { quest_id } => {
            quests::fake_complete(loader, quest_id, true).await
        }
        GrabAction::Equip { item_id } => {
            inventory::equip(
                loader,
                subscribe,
                cooldown,
                &ItemQuery::ItemId { item_id },
                false,
            )
            .await
        }
        GrabAction::Deposit { item_id } => {
            bank::deposit(loader, subscribe, &ItemQuery::ItemId { item_id }).await
        }
        GrabAction::Withdraw { item_id } => {
            bank::withdraw(loader, subscribe, &ItemQuery::ItemId { item_id }).await
        }
        GrabAction::Jump { cell } => player::jump(loader, &cell, None, true).await,
    }
}

async fn read(
    loader: &impl Loader,
    source: GrabSource,
) -> Result<Option<GrabSnapshot>, BridgeError> {
    if !ready(loader)? {
        return Ok(None);
    }
    Ok(Some(match source {
        GrabSource::Shop => {
            let shop = shops::current(loader)?;
            let ids = shop.iter().flat_map(|shop| &shop.items).flat_map(|item| {
                std::iter::once(item.item_id)
                    .chain(item.requirements.iter().map(|need| need.item_id))
            });
            let held = holdings(loader, ids)?;
            GrabSnapshot {
                heading: shop.as_ref().map(shop_heading),
                map: None,
                entries: shop
                    .iter()
                    .flat_map(|shop| &shop.items)
                    .map(|item| shop_entry(item, &held))
                    .collect(),
            }
        }
        GrabSource::Quests => {
            let mut loaded = quests::loaded_quests(loader)?;
            loaded.sort_by_key(|quest| quest.id);
            let ids = loaded.iter().flat_map(|quest| {
                quest
                    .requirements
                    .iter()
                    .map(|need| need.item_id)
                    .chain(quest.rewards.iter().map(|reward| reward.item.item_id))
            });
            let held = holdings(loader, ids)?;
            listing(loaded.iter().map(|quest| quest_entry(quest, &held)))
        }
        GrabSource::Inventory => {
            let patterns = Patterns::read(loader)?;
            listing(
                inventory::items(loader)?
                    .iter()
                    .map(|item| inventory_entry(item, &patterns)),
            )
        }
        GrabSource::TempInventory => listing(inventory::temp_items(loader)?.iter().map(temp_entry)),
        GrabSource::Bank => {
            let patterns = Patterns::read(loader)?;
            listing(bank::items(loader).await?.iter().map(|item| {
                let withdraw = Act::Game(GrabAction::Withdraw {
                    item_id: item.item_id,
                });
                item_entry(item, &patterns, vec![withdraw.into()])
            }))
        }
        GrabSource::Monsters => {
            let map = bridge::player::get_map(loader)?;
            let here = bridge::player::get_cell(loader)?.unwrap_or_default();
            let mut monsters = world::monsters(loader, None)?;
            monsters.sort_by_key(|monster| !monster.cell.eq_ignore_ascii_case(&here));
            GrabSnapshot {
                heading: None,
                map,
                entries: monsters
                    .iter()
                    .map(|monster| monster_entry(monster, &here))
                    .collect(),
            }
        }
    }))
}

fn listing(entries: impl Iterator<Item = Entry>) -> GrabSnapshot {
    GrabSnapshot {
        heading: None,
        map: None,
        entries: entries.collect(),
    }
}

async fn drops(
    loader: &impl Loader,
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    mon_map_id: MonMapId,
) -> Result<Option<GrabGroup>, BridgeError> {
    let Some(drops) = world::monster_drops(
        loader,
        Packets::<MonsterDropsPacket>::subscribe(subscribe),
        &MonsterQuery::MonMapId { mon_map_id },
    )
    .await?
    else {
        return Ok(None);
    };
    let held = holdings(loader, drops.iter().map(|drop| drop.item_id))?;
    Ok(Some(GrabGroup {
        title: "Drops",
        lines: drops
            .iter()
            .map(|drop| drop_line(drop, held.of(drop.item_id)))
            .collect(),
    }))
}

fn aura_line(aura: &Aura) -> GrabLine {
    let mut facts = Vec::new();
    if let Some(value) = aura.number() {
        facts.push(("Value", value.to_string()));
    }
    if let Some(category) = &aura.category {
        facts.push(("Category", category.clone()));
    }
    if aura.duration > 0.0 {
        facts.push(("Duration", format!("{}s", aura.duration)));
    }
    if aura.persistent {
        facts.push(("Tags", "Persistent".into()));
    }
    GrabLine {
        item_id: None,
        name: aura.name().to_owned(),
        quantity: aura.stack(),
        chance: None,
        needed: false,
        held: Holding::default(),
        max_stack: None,
        varies: false,
        facts,
    }
}

fn rarity(rarity: i32) -> Option<&'static str> {
    Some(match rarity {
        1 => "Enhancement +0",
        2 => "Enhancement +1",
        3 => "Enhancement +2",
        4 => "Enhancement +3",
        5 => "Enhancement +4",
        6 => "Enhancement +5",
        7 => "Enhancement +6",
        8 => "Enhancement +100",
        9 => "Enhancement +200",
        11 => "Common",
        12 => "Weird",
        13 => "Awesome",
        14 => "1% Drop",
        15 => "5% Drop",
        16 => "Boss Drop",
        17 => "Hidden Secret",
        18 => "Junk",
        19 => "Impossible",
        20 => "Artifact",
        21 => "Limited Time Drop",
        23 => "Crazy",
        24 => "Expensive",
        25 => "Placeholder",
        30 => "Rare",
        35 => "Epic",
        36 => "Champion",
        40 => "Verification Shop",
        50 => "Seasonal",
        55 => "Seasonal Rare",
        60 => "Event",
        65 => "Event Rare",
        67 => "Infinity",
        68 => "New Collection Chest",
        70 => "Limited Rare",
        75 => "Collector",
        80 => "Promo",
        81 => "Founder",
        88 => "Benevolent",
        90 => "Ultra Rare",
        91 => "Achievement Tracker",
        92 => "Upgrade Pack",
        93 => "Limited Quantity",
        94 => "Frostval Gifting",
        95 => "Super Ultra Rare",
        96 => "Kickstarter Backer",
        99 => "Custom Item",
        100 => "Legendary",
        _ => return None,
    })
}

const OWNED: &str = "Owned";

fn owned(held: Holding, max_stack: Option<i32>) -> String {
    let have = match max_stack {
        Some(stack) => format!("{}/{}", grouped(held.total), grouped(stack)),
        None => grouped(held.total),
    };
    match held.bank {
        0 => have,
        bank => format!("{have}, {} in bank", grouped(bank)),
    }
}

impl GrabGroup {
    pub(crate) fn refresh_drops(&mut self, held: &Holdings) -> bool {
        let mut changed = false;
        for line in &mut self.lines {
            let Some(id) = line.item_id else { continue };
            let next = held.of(id);
            if line.held == next {
                continue;
            }
            line.held = next;
            if let Some((_, value)) = line.facts.iter_mut().find(|(label, _)| *label == OWNED) {
                *value = owned(next, line.max_stack);
            }
            changed = true;
        }
        changed
    }
}

fn drop_line(drop: &Drop, held: Holding) -> GrabLine {
    let mut facts = Vec::new();
    if !drop.category.is_empty() {
        facts.push(("Category", drop.category.clone()));
    }
    if let Some(name) = drop.rarity.and_then(rarity) {
        facts.push(("Rarity", name.to_owned()));
    }
    if let Some(boosted) = drop
        .boosted_rate
        .filter(|boosted| Some(*boosted) != drop.rate)
    {
        facts.push(("With boost", percent(boosted)));
    }
    facts.push((OWNED, owned(held, drop.max_stack)));
    let tags: Vec<&str> = [
        (drop.member, "Member"),
        (drop.coins, "AC"),
        (drop.event_drop, "Event"),
        (drop.quest_gated, "Quest gated"),
    ]
    .into_iter()
    .filter_map(|(on, tag)| on.then_some(tag))
    .collect();
    if !tags.is_empty() {
        facts.push(("Tags", tags.join(", ")));
    }
    if !drop.required_quest_ids.is_empty() {
        let ids: Vec<String> = drop
            .required_quest_ids
            .iter()
            .map(ToString::to_string)
            .collect();
        facts.push(("Needs quests", ids.join(", ")));
    }
    if !drop.gating_quests.is_empty() {
        facts.push(("Needs quest names", drop.gating_quests.join(", ")));
    }
    if !drop.objective_of.is_empty() {
        facts.push(("Objective for", drop.objective_of.join(", ")));
    }
    GrabLine {
        item_id: Some(drop.item_id),
        name: drop.name.clone(),
        quantity: drop.quantity,
        chance: drop.rate,
        needed: false,
        held,
        max_stack: drop.max_stack,
        varies: drop.varies && drop.quantity > 1,
        facts,
    }
}

pub(crate) fn percent(value: f64) -> String {
    format!("{}%", (value * 100.0).round() / 100.0)
}

fn items(loader: &impl Loader) -> Result<Option<Vec<Item>>, BridgeError> {
    if !ready(loader)? {
        return Ok(None);
    }
    inventory::items(loader).map(Some)
}

fn raw(loader: &impl Loader, source: GrabSource) -> Result<Option<String>, BridgeError> {
    if !ready(loader)? {
        return Ok(None);
    }
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            Some(match source {
                GrabSource::Inventory => json(&w.inventory.items),
                GrabSource::TempInventory => json(&w.inventory.temp),
                GrabSource::Bank => json(&w.inventory.bank),
                GrabSource::Shop => json(w.shop.as_ref()?),
                GrabSource::Monsters => json(&w.room.monsters),
                GrabSource::Quests => json(&w.quests),
            })
        }));
    }
    let value = match source.game_path() {
        Some(path) => bridge::flash::get_game_object(loader, path)?
            .and_then(|json| serde_json::from_str(&json).ok()),
        None => serde_json::to_value(world::monsters(loader, None)?).ok(),
    };
    Ok(value
        .filter(|value: &serde_json::Value| !value.is_null())
        .and_then(|value| serde_json::to_string_pretty(&value).ok()))
}

#[derive(Default)]
pub(crate) struct Holdings(pub(crate) HashMap<i32, Holding>);

impl Holdings {
    fn of(&self, item_id: i32) -> Holding {
        self.0.get(&item_id).copied().unwrap_or_default()
    }
}

fn holdings(loader: &impl Loader, ids: impl Iterator<Item = i32>) -> Result<Holdings, BridgeError> {
    let mut held = Holdings::default();
    if let Some(s) = loader.session() {
        return Ok(s.read(|w| {
            for id in ids {
                held.0.entry(id).or_default();
            }
            let inv = &w.inventory;
            for (rows, bank) in [(&inv.items, false), (&inv.house, false), (&inv.bank, true)] {
                for i in rows {
                    if let Some(entry) = held.0.get_mut(&i.item_id) {
                        entry.total = entry.total.saturating_add(i.quantity);
                        if bank {
                            entry.bank = entry.bank.saturating_add(i.quantity);
                        }
                        entry.rank = i.class_rank.or(entry.rank);
                    }
                }
            }
            for i in &inv.temp {
                if let Some(entry) = held.0.get_mut(&i.item_id) {
                    entry.total = entry.total.saturating_add(i.quantity);
                }
            }
            held
        }));
    }
    let ids: Vec<_> = ids.map(|id| Value::Number(f64::from(id))).collect();
    if ids.is_empty() {
        return Ok(held);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "read all displayed counts and ranks in one call"
    )]
    if let Value::List(rows) = bridge::items::holdings(loader, Value::List(ids))? {
        for row in rows.into_iter().filter_map(inventory::row) {
            let Some(id) = row.positive("itemId") else {
                continue;
            };
            let entry = held.0.entry(id).or_default();
            let quantity: i32 = row.integer("quantity").unwrap_or_default();
            entry.total = entry.total.saturating_add(quantity);
            if row.flag("bank") {
                entry.bank = entry.bank.saturating_add(quantity);
            }
            entry.rank = row.integer("rank").or(entry.rank);
        }
    }
    Ok(held)
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

const RANKS: [i32; 10] = [
    0, 900, 3_600, 10_000, 22_500, 44_100, 78_400, 129_600, 202_500, 302_500,
];

fn reputation(faction: &str, points: i32) -> String {
    let reached = RANKS
        .iter()
        .rposition(|start| points >= *start)
        .unwrap_or_default();
    let rank = reached + 1;
    match points - RANKS[reached] {
        0 => format!("Rank {rank} {faction}"),
        extra => format!("Rank {rank} {faction} + {} rep", grouped(extra)),
    }
}

pub(crate) fn grouped(number: i32) -> String {
    let digits = number.unsigned_abs().to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    if number < 0 {
        text.insert(0, '-');
    }
    text
}

fn needs(requirements: &[ItemCount], held: &Holdings) -> Vec<GrabLine> {
    requirements
        .iter()
        .map(|need| GrabLine {
            item_id: Some(need.item_id),
            name: need.name.clone(),
            quantity: need.quantity,
            chance: None,
            needed: true,
            held: held.of(need.item_id),
            max_stack: None,
            varies: false,
            facts: Vec::new(),
        })
        .collect()
}

fn shop_heading(shop: &Shop) -> Heading {
    let items = match shop.items.len() {
        1 => "1 item".to_owned(),
        count => format!("{count} items"),
    };
    let mut facts = vec![format!("Shop ID {}", shop.id), items];
    for (on, kind) in [
        (shop.merge, "Merge"),
        (shop.limited, "Limited"),
        (shop.house, "House"),
    ] {
        if on {
            facts.push(kind.to_owned());
        }
    }
    Heading {
        name: shop.name.clone(),
        facts: facts.join(" · "),
    }
}

fn price(item: &ShopItem) -> String {
    match (item.cost, item.coins) {
        (0, _) if !item.requirements.is_empty() => "Merge".into(),
        (0, _) => "Free".into(),
        (cost, true) => format!("{} AC", grouped(cost)),
        (cost, false) => format!("{} gold", grouped(cost)),
    }
}

fn shop_entry(item: &ShopItem, held: &Holdings) -> Entry {
    let mut facts = vec![
        ("Item ID", item.item_id.to_string()),
        ("Shop item ID", item.shop_item_id.to_string()),
        ("Category", item.category.clone()),
        ("Price", price(item)),
    ];
    if item.quantity > 1 {
        facts.push(("Per purchase", item.quantity.to_string()));
    }
    if item.level > 0 {
        facts.push(("Level", item.level.to_string()));
    }
    if let Some(faction) = &item.faction {
        facts.push(("Reputation", reputation(&faction.name, faction.rep)));
    }
    let owned = held.of(item.item_id);
    match owned.rank {
        Some(rank) => facts.push(("Owned", format!("Rank {rank}"))),
        None if owned.total > 0 => facts.push(("Owned", grouped(owned.total))),
        None => {}
    }
    let groups = if item.requirements.is_empty() {
        Vec::new()
    } else {
        vec![GrabGroup {
            title: "Costs",
            lines: needs(&item.requirements, held),
        }]
    };
    Entry {
        key: i64::from(item.shop_item_id),
        name: item.name.clone(),
        id: item.item_id.to_string(),
        meta: price(item),
        badges: item.member.then_some("Member").into_iter().collect(),
        facts,
        groups,
        acts: vec![
            Act::Game(GrabAction::Buy {
                shop_item_id: item.shop_item_id,
            })
            .into(),
        ],
        drops_from: None,
        json: json(item),
    }
}

fn flags(coins: bool, member: bool) -> Vec<&'static str> {
    [(coins, "AC"), (member, "Member")]
        .into_iter()
        .filter_map(|(on, badge)| on.then_some(badge))
        .collect()
}

fn status_name(status: QuestStatus) -> &'static str {
    match status {
        QuestStatus::Available => "Available",
        QuestStatus::InProgress => "In progress",
        QuestStatus::Done => "Done",
        QuestStatus::WaitingForReset => "Waiting for reset",
        QuestStatus::Locked => "Locked",
    }
}

fn quest_entry(quest: &Quest, held: &Holdings) -> Entry {
    let status = quest.status;
    let mut badges = Vec::new();
    match quest.cadence {
        Cadence::None => {}
        Cadence::Daily => badges.push("Daily"),
        Cadence::Weekly => badges.push("Weekly"),
        Cadence::Monthly => badges.push("Monthly"),
    }
    if quest.once {
        badges.push("Once");
    }
    let mut groups = Vec::new();
    if !quest.requirements.is_empty() {
        groups.push(GrabGroup {
            title: "Requirements",
            lines: needs(&quest.requirements, held),
        });
    }
    if !quest.rewards.is_empty() {
        groups.push(GrabGroup {
            title: "Rewards",
            lines: quest
                .rewards
                .iter()
                .map(|reward| GrabLine {
                    item_id: Some(reward.item.item_id),
                    name: reward.item.name.clone(),
                    quantity: reward.item.quantity,
                    chance: (reward.kind != RewardKind::Choice && reward.drop_chance < 100.0)
                        .then_some(reward.drop_chance),
                    needed: false,
                    held: held.of(reward.item.item_id),
                    max_stack: None,
                    varies: false,
                    facts: Vec::new(),
                })
                .collect(),
        });
    }
    let mut acts = Vec::new();
    if status == QuestStatus::Available {
        acts.push(Act::Game(GrabAction::Accept { quest_id: quest.id }).into());
    }
    acts.push(Act::Register { quest_id: quest.id }.into());
    if status != QuestStatus::Done {
        acts.push(Act::Game(GrabAction::FakeComplete { quest_id: quest.id }).into());
    }
    Entry {
        key: i64::from(quest.id),
        name: quest.name.clone(),
        id: quest.id.to_string(),
        meta: match status {
            QuestStatus::Available => String::new(),
            status => status_name(status).into(),
        },
        badges,
        facts: vec![
            ("Quest ID", quest.id.to_string()),
            ("Status", status_name(status).into()),
        ],
        groups,
        acts,
        drops_from: None,
        json: json(quest),
    }
}

#[derive(Default)]
struct Patterns(HashMap<i32, String>);

#[derive(Deserialize)]
struct Pattern {
    #[serde(rename = "ID", default, deserialize_with = "wire::integer")]
    id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "wire::text")]
    name: String,
}

impl Patterns {
    fn read(loader: &impl Loader) -> Result<Self, BridgeError> {
        if loader.session().is_some() {
            return Ok(Self::default());
        }
        let patterns: Vec<Pattern> = bridge::flash::get_game_object(loader, "world.enhp")?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Ok(Self(
            patterns
                .into_iter()
                .filter_map(|pattern| Some((pattern.id?, pattern.name)))
                .collect(),
        ))
    }

    fn name(&self, pattern_id: i32) -> String {
        self.0
            .get(&pattern_id)
            .cloned()
            .unwrap_or_else(|| format!("Pattern {pattern_id}"))
    }
}

fn item_facts(item: &Item, patterns: &Patterns) -> Vec<(&'static str, String)> {
    let mut facts = vec![
        ("Item ID", item.item_id.to_string()),
        ("Category", item.category.clone()),
        (
            "Quantity",
            format!("{}/{}", grouped(item.quantity), grouped(item.max_stack)),
        ),
    ];
    if let Some(rank) = item.class_rank {
        facts.push(("Rank", rank.to_string()));
    }
    if let Some(points) = item.class_points {
        facts.push(("Class points", grouped(points)));
    }
    if let Some(enhancement) = &item.enhancement {
        if let Some(pattern_id) = enhancement.pattern_id {
            facts.push(("Enhancement", patterns.name(pattern_id)));
        }
        if let Some(proc_id) = enhancement.proc_id {
            let special = enhancements::special_name(proc_id)
                .map_or_else(|| format!("Special {proc_id}"), str::to_owned);
            facts.push(("Special", special));
        }
    }
    facts
}

fn count(quantity: i32) -> String {
    if quantity > 1 {
        format!("×{}", grouped(quantity))
    } else {
        String::new()
    }
}

fn inventory_entry(item: &Item, patterns: &Patterns) -> Entry {
    let item_id = item.item_id;
    let acts = if item.equipped {
        Vec::new()
    } else {
        vec![
            Act::Game(GrabAction::Equip { item_id }).into(),
            Act::Game(GrabAction::Deposit { item_id }).into(),
        ]
    };
    let mut entry = item_entry(item, patterns, acts);
    if item.equipped {
        entry.badges.insert(0, "Equipped");
    }
    entry
}

fn item_entry(item: &Item, patterns: &Patterns, acts: Vec<Offer>) -> Entry {
    Entry {
        key: i64::from(item.item_id),
        name: item.name().to_owned(),
        id: item.item_id.to_string(),
        meta: count(item.quantity),
        badges: flags(item.coins(), item.member()),
        facts: item_facts(item, patterns),
        groups: Vec::new(),
        acts,
        drops_from: None,
        json: json(item),
    }
}

fn temp_entry(item: &TempItem) -> Entry {
    Entry {
        key: i64::from(item.item_id),
        name: item.name.clone(),
        id: item.item_id.to_string(),
        meta: format!("{}/{}", grouped(item.quantity), grouped(item.max_stack)),
        badges: Vec::new(),
        facts: vec![
            ("Item ID", item.item_id.to_string()),
            (
                "Quantity",
                format!("{}/{}", grouped(item.quantity), grouped(item.max_stack)),
            ),
        ],
        groups: Vec::new(),
        acts: Vec::new(),
        drops_from: None,
        json: json(item),
    }
}

fn monster_entry(monster: &Monster, here: &str) -> Entry {
    let in_cell = monster.cell.eq_ignore_ascii_case(here);
    let mon_map_id = monster.mon_map_id;
    let mut facts = vec![
        ("MonMapID", mon_map_id.to_string()),
        ("Monster ID", monster.monster_id.to_string()),
        ("Cell", monster.cell.clone()),
        ("Level", monster.level.to_string()),
    ];
    if in_cell {
        facts.push((
            "Health",
            format!(
                "{}/{}",
                grouped(monster.hp.max(0.0) as i32),
                grouped(monster.max_hp as i32)
            ),
        ));
    }
    if !monster.race.is_empty() {
        facts.push(("Race", monster.race.clone()));
    }
    let mut badges = Vec::new();
    if in_cell && monster.state == Some(State::Combat) {
        badges.push("In combat");
    }
    if monster.aggressive {
        badges.push("Aggressive");
    }
    let groups = if monster.auras.is_empty() {
        Vec::new()
    } else {
        vec![GrabGroup {
            title: "Auras",
            lines: monster.auras.iter().map(aura_line).collect(),
        }]
    };
    Entry {
        key: i64::from(mon_map_id.0),
        name: monster.name.clone(),
        id: mon_map_id.to_string(),
        meta: monster.cell.clone(),
        badges,
        facts,
        groups,
        acts: vec![Offer {
            act: Act::Game(GrabAction::Jump {
                cell: monster.cell.clone(),
            }),
            enabled: !in_cell,
        }],
        drops_from: in_cell.then_some(mon_map_id),
        json: json(monster),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::testing::{FakeLoader, packet, readiness, value};

    fn matching(args: &[Value], items: serde_json::Value) -> Value {
        let [Value::List(ids)] = args else {
            panic!("expected a list of item IDs");
        };
        let Value::List(mut rows) = value(items) else {
            panic!("expected a list of items");
        };
        rows.retain(|row| matches!(row, Value::Object(row) if ids.contains(&row["itemId"])));
        Value::List(rows)
    }

    fn game(quests: serde_json::Value) -> FakeLoader {
        FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "bank.isLoaded" => Value::Bool(true),
                "quests.getLoaded" => value(quests.clone()),
                "items.holdings" => matching(
                    args,
                    json!([
                       {"itemId":1,"quantity":3}, {"itemId":1,"quantity":4,"bank":true},
                       {"itemId":2,"quantity":5}
                    ]),
                ),
                "inventory.getItems" => value(json!([
                    { "itemId": 1, "name": "Bone Dust", "quantity": 3, "maxStack": 99 },
                    { "itemId": 10, "name": "Echo", "quantity": 1, "maxStack": 1,
                      "category": "Class", "classRank": 10, "classPoints": 302500, "enhId": 5, "enhLevel": 100,
                      "enhPatternId": 9 },
                    { "itemId": 11, "name": "Blade of Awe", "quantity": 1, "maxStack": 1,
                      "category": "Sword", "enhId": 6, "enhLevel": 100, "enhPatternId": 10,
                      "enhProcId": 9 }
                ])),
                "flash.getGameObject" if args == [Value::String("world.enhp".into())] => {
                    Value::String(
                        json!([{ "ID": 9, "sName": "Lucky" }, { "ID": 10, "sName": "Forge" }])
                            .to_string(),
                    )
                }
                "tempInventory.getItems" => value(json!([
                    { "itemId": 2, "name": "Slime Sample", "quantity": 5, "maxStack": 5 }
                ])),
                "bank.getItems" => value(json!([
                    { "itemId": 1, "name": "Bone Dust", "quantity": 4, "maxStack": 99 }
                ])),
                "player.getCell" => Value::String("Enter".into()),
                "player.getMap" => Value::String("lair".into()),
                "flash.getGameObject" if args == [Value::String("world.shopinfo".into())] => {
                    Value::String(
                        json!({ "ShopID": 1234, "sName": "Dragon Merge Shop",
                                "Location": "alchemy,alchemyacademy", "items": [] })
                        .to_string(),
                    )
                }
                "world.getMonsters" => value(json!([monster(4.0, "r3"), monster(3.0, "Enter")])),
                callback => panic!("unexpected call {callback}"),
            })
        })
    }

    fn monster(mon_map_id: f64, cell: &str) -> serde_json::Value {
        let fighting = cell == "Enter";
        json!({
            "monMapId": mon_map_id, "monsterId": 2045, "name": "Dragon", "race": "Dragonkin",
            "cell": cell, "hp": 800, "maxHp": 800, "level": 25,
            "state": if fighting { 2 } else { 1 }, "available": true, "aggressive": false,
            "auras": if fighting { json!([{ "name": "Burn", "stack": 2, "duration": 5 }]) } else { json!([]) }
        })
    }

    fn quest(id: i32, status: &str) -> serde_json::Value {
        json!({
            "id": id,
            "name": format!("Quest {id}"),
            "once": true,
            "status": status,
            "requirements": [
                { "itemId": 1, "name": "Bone Dust", "quantity": 10 },
                { "itemId": 2, "name": "Slime Sample", "quantity": 5 }
            ],
            "rewards": []
        })
    }

    #[tokio::test(flavor = "local")]
    async fn a_watched_source_hears_only_the_packets_that_change_it() {
        let events = std::rc::Rc::new(crate::bridge::Events::default());
        let watching = |source| {
            let (changed, changes) = async_channel::bounded(1);
            let events = events.clone();
            tokio::task::spawn_local(async move {
                let loader = FakeLoader::new(|callback, _| panic!("unexpected {callback}"));
                let job = GrabJob::Watch { source, changed };
                let subscribe = |wants| events.subscribe(wants);
                run(&loader, subscribe, &CombatCooldown::default(), job).await;
            });
            changes
        };
        let settle = || async {
            for _ in 0..4 {
                tokio::task::yield_now().await;
            }
        };
        let (shop, quests, bank, monsters) = (
            watching(GrabSource::Shop),
            watching(GrabSource::Quests),
            watching(GrabSource::Bank),
            watching(GrabSource::Monsters),
        );
        settle().await;
        let heard = |events: &[&async_channel::Receiver<()>]| {
            events
                .iter()
                .map(|changes| changes.try_recv().is_ok())
                .collect::<Vec<_>>()
        };

        for (cmd, expected) in [
            ("loadShop", [true, false, false, false]),
            ("getQuests2", [false, true, false, false]),
            ("getDrop", [true, true, true, true]),
            ("bankToInv", [true, true, true, true]),
            ("ct", [false, false, false, false]),
        ] {
            events.publish(&packet(json!({ "cmd": cmd })));
            settle().await;
            assert_eq!(
                heard(&[&shop, &quests, &bank, &monsters]),
                expected,
                "{cmd}"
            );
        }
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn holdings_include_house_items_and_only_count_a_loaded_bank() {
        let (_player, bridge) =
            bridge::tests::as3_fixture("as3/tests/reads", "target/holdings.swf");
        let mut world = json!({
            "myAvatar": {
                "items": [{"ItemID": 10, "iQty": 1}],
                "tempitems": [{"ItemID": 11, "iQty": 2}],
                "houseitems": [{"ItemID": 12, "sType": "Floor Item", "iQty": 3}, {"ItemID": 42, "iQty": 4}]
            },
            "bankinfo": {"BankArray": [{"ItemID": 12, "iQty": 5}]}
        });
        let current = |world| {
            bridge
                .call("setWorld", vec![bridge::from_json(world)])
                .unwrap();
            holdings(&bridge, [10, 11, 12, 12].into_iter()).unwrap()
        };
        let held = current(world.clone());
        assert_eq!(held.of(10).total, 1);
        assert_eq!(held.of(11).total, 2);
        assert_eq!(held.of(12).total, 3);
        assert_eq!(held.of(42).total, 0);
        world["myAvatar"]["bank"] = json!([]);
        let held = current(world);
        assert_eq!((held.of(12).total, held.of(12).bank), (8, 5));
    }

    #[tokio::test]
    async fn empty_quest_lists_skip_the_holdings_lookup() {
        let loader = game(json!([]));
        let snapshot = read(&loader, GrabSource::Quests).await.unwrap().unwrap();
        assert!(snapshot.entries.is_empty());
        assert_eq!(loader.calls(), ["player.getReadiness", "quests.getLoaded"]);
    }

    #[tokio::test]
    async fn loaded_quests_list_in_id_order_with_what_you_hold() {
        let loader = game(json!([quest(30, "done"), quest(12, "available")]));
        let snapshot = read(&loader, GrabSource::Quests).await.unwrap().unwrap();
        let ids: Vec<_> = snapshot.entries.iter().map(|entry| entry.key).collect();
        assert_eq!(ids, [12, 30]);
        let needs = &snapshot.entries[0].groups[0].lines;
        assert_eq!(
            needs
                .iter()
                .map(|line| (line.name.as_str(), line.held.total, line.quantity))
                .collect::<Vec<_>>(),
            [("Bone Dust", 7, 10), ("Slime Sample", 5, 5)]
        );
        assert_eq!(needs[0].held.bank, 4);
        assert_eq!(
            loader.total_calls(),
            3,
            "readiness, quests and their holdings"
        );
    }

    #[tokio::test]
    async fn only_available_quests_offer_accept_and_done_ones_skip_fake_complete() {
        let loader = game(json!([
            quest(1, "available"),
            quest(2, "inProgress"),
            quest(3, "done")
        ]));
        let snapshot = read(&loader, GrabSource::Quests).await.unwrap().unwrap();
        let labels = |index: usize| {
            snapshot.entries[index]
                .acts
                .iter()
                .map(|offer| offer.act.label())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(0), ["Accept", "Register quest", "Fake complete"]);
        assert_eq!(labels(1), ["Register quest", "Fake complete"]);
        assert_eq!(labels(2), ["Register quest"]);
    }

    #[tokio::test]
    async fn monsters_in_your_cell_list_first_and_offer_jump_to_only_elsewhere() {
        let loader = game(json!([]));
        let snapshot = read(&loader, GrabSource::Monsters).await.unwrap().unwrap();
        assert_eq!(snapshot.map.as_deref(), Some("lair"));
        let offers: Vec<_> = snapshot
            .entries
            .iter()
            .map(|entry| (entry.key, entry.acts[0].act.label(), entry.acts[0].enabled))
            .collect();
        assert_eq!(offers, [(3, "Jump to", false), (4, "Jump to", true)]);
        let drops_from: Vec<_> = snapshot
            .entries
            .iter()
            .map(|entry| entry.drops_from)
            .collect();
        assert_eq!(drops_from, [Some(MonMapId(3)), None]);
        assert_eq!(snapshot.heading, None);
        let health = |index: usize| {
            snapshot.entries[index]
                .facts
                .iter()
                .any(|(label, _)| *label == "Health")
        };
        assert_eq!((health(0), health(1)), (true, false));
        assert_eq!(snapshot.entries[0].badges, ["In combat"]);
        let burn = &snapshot.entries[0].groups[0].lines[0];
        assert_eq!(
            (burn.name.as_str(), burn.quantity, burn.facts.clone()),
            ("Burn", 2, vec![("Duration", "5s".to_owned())])
        );
    }

    #[tokio::test]
    async fn held_items_offer_moving_them_but_not_picking_them_up() {
        let loader = game(json!([]));
        let mut offered = Vec::new();
        for source in [
            GrabSource::Inventory,
            GrabSource::TempInventory,
            GrabSource::Bank,
        ] {
            let snapshot = read(&loader, source).await.unwrap().unwrap();
            let labels: Vec<_> = snapshot.entries[0]
                .acts
                .iter()
                .map(|offer| offer.act.label())
                .collect();
            offered.push(labels);
        }
        assert_eq!(
            offered,
            [vec!["Equip", "To bank"], vec![], vec!["To inventory"]]
        );
    }

    #[tokio::test]
    async fn classes_show_their_rank_and_gear_names_its_enhancement() {
        let loader = game(json!([]));
        let snapshot = read(&loader, GrabSource::Inventory).await.unwrap().unwrap();
        let entry = |key: i64| {
            let entry = snapshot
                .entries
                .iter()
                .find(|entry| entry.key == key)
                .unwrap();
            let facts: Vec<_> = entry
                .facts
                .iter()
                .map(|(label, value)| (*label, value.as_str()))
                .collect();
            (entry.meta.clone(), facts)
        };
        assert_eq!(
            entry(10),
            (
                String::new(),
                vec![
                    ("Item ID", "10"),
                    ("Category", "Class"),
                    ("Quantity", "1/1"),
                    ("Rank", "10"),
                    ("Class points", "302,500"),
                    ("Enhancement", "Lucky"),
                ]
            )
        );
        assert_eq!(
            entry(11).1[3..],
            [("Enhancement", "Forge"), ("Special", "Valiance")]
        );
    }

    fn blacksmith() -> FakeLoader {
        FakeLoader::new(|callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "items.holdings" => matching(args, json!([{"itemId":10, "quantity":1, "rank":10}])),
                "shops.getShop" => value(json!({
                    "id": 1234, "name": "Blacksmith", "items": [
                        { "shopItemId": 7, "itemId": 70, "name": "Iron Helm", "cost": 10 },
                        { "shopItemId": 8, "itemId": 80, "name": "Dragon Blade", "cost": 40,
                          "coins": true, "member": true },
                        { "shopItemId": 9, "itemId": 10, "name": "Echo", "category": "Class" },
                        { "shopItemId": 11, "itemId": 90, "name": "Grove Cape",
                          "faction": { "id": 20, "name": "Arcangrove", "rep": 302500 } },
                        { "shopItemId": 12, "itemId": 91, "name": "Grove Helm",
                          "faction": { "id": 20, "name": "Arcangrove", "rep": 50000 } }
                    ]
                })),
                callback => panic!("unexpected call {callback}"),
            })
        })
    }

    #[tokio::test]
    async fn a_shop_item_leaves_its_currency_to_the_price() {
        let snapshot = read(&blacksmith(), GrabSource::Shop)
            .await
            .unwrap()
            .unwrap();
        let dragon_blade = &snapshot.entries[1];
        assert_eq!(
            (dragon_blade.meta.as_str(), dragon_blade.badges.as_slice()),
            ("40 AC", ["Member"].as_slice())
        );
    }

    #[tokio::test]
    async fn a_shop_counts_class_points_and_reputation_in_ranks() {
        let snapshot = read(&blacksmith(), GrabSource::Shop)
            .await
            .unwrap()
            .unwrap();
        let fact = |index: usize, label: &str| {
            snapshot.entries[index]
                .facts
                .iter()
                .find(|(named, _)| *named == label)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(fact(2, "Owned").as_deref(), Some("Rank 10"));
        assert_eq!(fact(3, "Reputation").as_deref(), Some("Rank 10 Arcangrove"));
        assert_eq!(
            fact(4, "Reputation").as_deref(),
            Some("Rank 6 Arcangrove + 5,900 rep")
        );
    }

    #[tokio::test]
    async fn every_shop_listing_offers_buy() {
        let snapshot = read(&blacksmith(), GrabSource::Shop)
            .await
            .unwrap()
            .unwrap();
        let offers: Vec<_> = snapshot
            .entries
            .iter()
            .flat_map(|entry| entry.acts.clone())
            .collect();
        assert_eq!(
            offers,
            [7, 8, 9, 11, 12]
                .map(|shop_item_id| Offer::from(Act::Game(GrabAction::Buy { shop_item_id })))
        );
    }

    #[test]
    fn a_whole_shop_exports_as_the_game_holds_it() {
        let loader = game(json!([]));
        let text = raw(&loader, GrabSource::Shop).unwrap().unwrap();
        let shop: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(shop["Location"], "alchemy,alchemyacademy");
        assert!(text.contains('\n'));
    }

    #[test]
    fn drop_details_hold_what_the_row_leaves_out() {
        let line = drop_line(
            &Drop {
                item_id: 11,
                name: "Frogzard Scale".into(),
                quantity: 4,
                rate: Some(25.0),
                boosted_rate: Some(37.5),
                event_drop: true,
                quest_gated: true,
                required_quest_ids: vec![4567],
                category: "Resource".into(),
                member: true,
                coins: false,
                rarity: Some(16),
                max_stack: Some(100),
                varies: true,
                gating_quests: vec!["Spin the Wheel".into()],
                objective_of: vec!["Bounty Hunter".into()],
            },
            Holding {
                total: 4,
                bank: 1,
                ..Default::default()
            },
        );
        assert_eq!(
            (line.item_id, line.quantity, line.varies),
            (Some(11), 4, true)
        );
        assert_eq!(
            line.facts,
            [
                ("Category", "Resource".to_owned()),
                ("Rarity", "Boss Drop".to_owned()),
                ("With boost", "37.5%".to_owned()),
                ("Owned", "4/100, 1 in bank".to_owned()),
                ("Tags", "Member, Event, Quest gated".to_owned()),
                ("Needs quests", "4567".to_owned()),
                ("Needs quest names", "Spin the Wheel".to_owned()),
                ("Objective for", "Bounty Hunter".to_owned()),
            ]
        );
        let mut drops = GrabGroup {
            title: "Drops",
            lines: vec![line],
        };
        let empty = Holdings::default();
        assert!(drops.refresh_drops(&empty));
        assert_eq!(drops.lines[0].held.total, 0);
        assert_eq!(drops.lines[0].facts[3].1, "0/100");
        assert!(!drops.refresh_drops(&empty));
    }

    #[test]
    fn quests_load_from_lists_and_ranges() {
        assert_eq!(
            LoadKind::Quests.parse("4567, 4570-4572 4569"),
            Ok(Load::Quests(vec![4567, 4570, 4571, 4572, 4569]))
        );
        assert_eq!(
            LoadKind::Quests.parse("12-10,11"),
            Ok(Load::Quests(vec![10, 11, 12]))
        );
    }

    #[test]
    fn a_quest_load_refuses_bad_ids_and_more_than_a_hundred() {
        assert_eq!(LoadKind::Quests.parse(" , "), Err(LoadProblem::Empty));
        assert_eq!(LoadKind::Quests.parse("12, abc"), Err(LoadProblem::NotAnId));
        assert_eq!(LoadKind::Quests.parse("0-5"), Err(LoadProblem::NotAnId));
        assert_eq!(LoadKind::Quests.parse("1-100").map(|_| ()), Ok(()));
        assert_eq!(LoadKind::Quests.parse("1-101"), Err(LoadProblem::TooMany));
        assert_eq!(
            LoadKind::Quests.parse("1-60, 100-160"),
            Err(LoadProblem::TooMany)
        );
    }

    #[test]
    fn shops_take_one_id_and_the_armor_customizer_takes_none() {
        assert_eq!(LoadKind::Shop.parse(" 1234 "), Ok(Load::Shop(1234)));
        assert_eq!(LoadKind::HairShop.parse("12"), Ok(Load::HairShop(12)));
        assert_eq!(LoadKind::Shop.parse("1, 2"), Err(LoadProblem::NotAnId));
        assert_eq!(LoadKind::Shop.parse(""), Err(LoadProblem::Empty));
        assert_eq!(
            LoadKind::ArmorCustomizer.parse("anything"),
            Ok(Load::ArmorCustomizer)
        );
    }

    #[test]
    fn large_numbers_get_thousands_separators() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(-1234567), "-1,234,567");
    }
}
