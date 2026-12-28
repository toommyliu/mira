use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mira_protocol::{ItemId, MonMapId, QuestId};

use crate::combat::Readiness;
use crate::enhancement::ENHANCED_SLOTS;
use crate::faction::Faction;
use crate::inventory::{self, DropOffer, Item, Pool, TempItem};
use crate::map::MapFile;
use crate::player::Me;
use crate::quest::{self, Held, Quest, QuestStatus, TurnInError};
use crate::room::Room;
use crate::session::{Aggro, CounterHold, Phase};
use crate::shop::Shop;

#[derive(Debug, Clone)]
pub struct World {
    pub phase: Phase,
    pub room: Option<Arc<Room>>,
    pub map: Option<Arc<MapFile>>,
    pub me: Option<Arc<Me>>,
    pub inventory: Arc<Vec<Item>>,
    pub temp: Vec<TempItem>,
    pub drops: Vec<DropOffer>,
    pub factions: Vec<Faction>,
    pub quests: Arc<BTreeMap<QuestId, Quest>>,
    pub accepted_quests: BTreeSet<QuestId>,
    pub shop: Option<Arc<Shop>>,
    pub bank: Option<Arc<Vec<Item>>>,
    pub procs: Arc<HashMap<u32, String>>,
    pub target: Option<MonMapId>,
    pub readiness: BTreeMap<String, Readiness>,
    pub global_cooldown: Option<Instant>,
    pub skill_timing: BTreeMap<String, SkillTiming>,
    pub action_locks: BTreeMap<&'static str, ActionLock>,
    pub settings: Settings,
}

#[derive(Debug, Clone, Copy)]
pub struct SkillTiming {
    pub last_use: Option<Instant>,
    pub cooldown: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
pub struct ActionLock {
    pub used: Option<Instant>,
    pub cooldown: Duration,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub counter_hold: CounterHold,
    pub aggro: Option<Aggro>,
    pub anti_afk: bool,
    pub room: Option<u32>,
    pub auto_relogin: bool,
    pub trace_packets: bool,
}

impl World {
    pub(crate) fn connecting(phase: Phase, trace_packets: bool) -> World {
        World {
            phase,
            room: None,
            map: None,
            me: None,
            inventory: Arc::default(),
            temp: Vec::new(),
            drops: Vec::new(),
            factions: Vec::new(),
            quests: Arc::default(),
            accepted_quests: BTreeSet::new(),
            shop: None,
            bank: None,
            procs: Arc::default(),
            target: None,
            readiness: BTreeMap::new(),
            global_cooldown: None,
            skill_timing: BTreeMap::new(),
            action_locks: BTreeMap::new(),
            settings: Settings {
                trace_packets,
                ..Settings::default()
            },
        }
    }

    pub fn held(&self) -> Held<'_> {
        Held {
            items: &self.inventory,
            temp: &self.temp,
        }
    }

    pub fn has_room(&self, id: ItemId, pool: Pool) -> bool {
        self.me
            .as_deref()
            .is_some_and(|me| !inventory::no_room(&self.inventory, id, pool, me, 0))
    }

    pub fn enhancement_name(&self, item: &Item) -> Option<String> {
        if !ENHANCED_SLOTS.contains(&item.info.slot.as_str()) {
            return None;
        }
        item.enhancement.as_ref()?.name(&self.procs)
    }

    pub fn quest_status(&self, quest: &Quest) -> Option<QuestStatus> {
        let me = self.me.as_deref()?;
        Some(quest::status(quest, me, self.held(), &self.factions))
    }

    pub fn turn_in_limit(&self, quest: &Quest) -> Result<u32, TurnInError> {
        quest::turn_in_limit(quest, self.held())
    }

    pub fn purchase_refusal(
        &self,
        shop: &Shop,
        listing: &crate::shop::ShopItem,
        qty: u32,
    ) -> Option<crate::shop::PurchaseRefusal> {
        let me = self.me.as_deref()?;
        let inventory = inventory::Inventory {
            items: Arc::clone(&self.inventory),
            ..inventory::Inventory::default()
        };
        listing.refusal(shop, me, self.held(), &self.factions, qty, &inventory)
    }
}
